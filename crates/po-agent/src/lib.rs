//! `po-agent` - the loop that makes the models work.
//!
//! It assembles the four other crates: the router chooses *who* answers, the provider carries
//! the request, the tools act on the disk, the session keeps the books.
//!
//! Two points set it apart from an ordinary agent loop:
//!
//! - the model is **chosen on every turn** based on the context size and the current budget
//!   mode, rather than fixed at startup;
//! - the `task` tool delegates to a **subagent whose model may be different** - this is the
//!   mechanism that lets a cloud orchestrator put local models to work.

pub mod awareness;
pub mod experience;
pub mod goals;
pub mod mentions;
pub mod orchestrate;
pub mod pack;
pub mod reliability;
pub mod replay;
pub mod plan;
pub mod question;
pub mod review;
pub mod session;
pub mod store;
pub mod subagents;
pub mod watch;
pub mod work_mode;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use po_core::tool::Permission;
use po_core::{
    Completion, ContentBlock, Message, ModelSpec, StopReason, ToolOutcome, ToolSpec, Usage,
};
use po_provider::{Provider, ProviderError};
use po_router::{Demand, Reason, Router, TaskClass};
use po_tools::{Registry, ToolContext};
use subagents::{Profile, SubagentSettings, ToolScope};
use work_mode::{Gate, WorkMode, WorkModeHandle};
use serde_json::{Value, json};

pub use session::{ContextBreakdown, Session};
pub use store::{SavedSession, SessionStore, SessionSummary, StoreError};

/// Model/tool round trips granted to a turn before it is *offered to go on*, not ended: a long
/// task is not cut short (see the continuation in [`Agent::run_steps`]). The bound is what makes
/// a turn that does not converge say so instead of burning the budget in silence.
const TURN_STEPS: usize = 40;
/// What the model is told when the turn goes on: without it, it would hand back a second time at
/// once, believing its previous reply was the end of the exchange.
const KEEP_GOING_PROMPT: &str = "[This turn reached the round-trip limit Po grants it, and Po chose to \
     go on rather than end it. Take up where you stopped and finish the task, with the tools: no \
     recap of what you did, no question. Only stop if the task is genuinely finished - then say so \
     in one line, without another tool call.]";
/// A tool call as seen by the loop detection: what was asked and what came back.
#[derive(Clone, Copy, PartialEq, Eq)]
struct CallTrace {
    /// The call and its result together: the same call bringing back the same result taught
    /// nothing new.
    fingerprint: u64,
    failed: bool,
}

impl CallTrace {
    fn of(name: &str, input: &Value, outcome: &ToolOutcome) -> Self {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        name.hash(&mut hasher);
        input.to_string().hash(&mut hasher);
        outcome.content.hash(&mut hasher);
        Self { fingerprint: hasher.finish(), failed: outcome.is_error }
    }
}

/// Whether the last calls go round in circles: more than half of them repeat an earlier call
/// with the same result, or the last ten all failed. Otherwise the turn makes progress, however
/// long it is.
fn is_looping(calls: &std::collections::VecDeque<CallTrace>) -> bool {
    if calls.len() < 8 {
        return false;
    }
    let mut seen = std::collections::HashSet::new();
    let repeats = calls.iter().filter(|c| !seen.insert(c.fingerprint)).count();
    let failing = calls.len() >= 10 && calls.iter().rev().take(10).all(|c| c.failed);
    repeats * 2 > calls.len() || failing
}

/// Joined to tool results when the model has worked a while without a word to the user: on a
/// long task the user wants to follow along, not only read a report at the end.
const UPDATE_REMINDER: &str = "[The user has not heard from you for a while. Before your next tool call, tell them in one or two short sentences what you found since your last update and what you are doing next, in their language, as plain text in your answer (not in your reasoning) - never what you already told them. Then continue the task.]";
/// Steps with tools and no text before the user is told where things stand; fewer when they
/// take long.
const UPDATE_AFTER_STEPS: usize = 4;
const UPDATE_AFTER_SECS: u64 = 90;

/// Told to the model for a change attempted in auto mode before its goals were set.
const GOALS_FIRST: &str = "auto mode: nothing is changed before you commit to your goals. Finish exploring if needed, \
then call `goals` (action=set) with a few concrete goals, each with a shell check that exits 0 only when the goal is \
met; then make this change again.";

/// What a verification of the goals led to.
enum GoalsOutcome {
    /// Every check passed: the turn may end.
    Met,
    /// Something failed: the model reads why and goes on.
    Again(String),
    /// Still failing after the rounds allowed: the user is told what is missing.
    GiveUp,
}

/// Po Labs' tool that builds and installs a change.
const APPLY: &str = "po_apply";

/// Whether a call changes the workspace or the machine: what auto mode holds back until the
/// goals are set. Reading, searching and running a command that writes nothing stay free.
fn changes_something(name: &str, input: &Value, workspace: &std::path::Path) -> bool {
    match name {
        // Writing a new test first is how good checks are made: allowed before the goals.
        "write" => {
            let path = input.get("path").and_then(Value::as_str).unwrap_or("");
            !(goals::is_test_file(std::path::Path::new(path)) && !workspace.join(path).exists())
        }
        "edit" | APPLY => true,
        "bash" => po_tools::shell::is_statically_mutating(input.get("command").and_then(Value::as_str).unwrap_or("")),
        _ => false,
    }
}

/// Two folders written differently (separators, case on Windows, a trailing slash) are the same.
fn same_dir(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        let s = s.trim().replace('\\', "/");
        let s = s.trim_end_matches('/').to_owned();
        if cfg!(windows) { s.to_lowercase() } else { s }
    };
    norm(a) == norm(b)
}

/// Whether the user is due a word on the progress, after `steps` silent steps over `elapsed`.
fn update_due(steps: usize, elapsed: std::time::Duration) -> bool {
    steps >= UPDATE_AFTER_STEPS || (steps >= 2 && elapsed.as_secs() >= UPDATE_AFTER_SECS)
}

/// Whether a failed call is a snag of the tool itself, not a refusal already told apart (the
/// user's no, the plan mode's gate, a boundary, arguments that did not read).
fn is_ordinary_failure(tool: &str, content: &str) -> bool {
    // A shell that exits non-zero (grep finding nothing, a test run failing while the model fixes
    // it) is how the work goes, not a snag.
    !(tool == "bash" && content.starts_with("exit code "))
        && content != USER_REFUSED
        && content != INVALID_ARGUMENTS_REPLY
        && !content.starts_with(work_mode::PLAN_REFUSAL)
        && !content.starts_with("call refused by the harness")
        && !content.ends_with(OUTSIDE_BOUNDARY)
}

/// A failed call the model is answerable for: what [`reliability`] counts against it. Not a
/// refusal (the user's, the harness's, the mode's), nor a shell exiting non-zero.
fn model_fault(tool: &str, outcome: &ToolOutcome) -> bool {
    outcome.is_error && (outcome.content == INVALID_ARGUMENTS_REPLY || is_ordinary_failure(tool, &outcome.content))
}

/// Searches the archive of compacted messages.
const RECALL: &str = "recall";
/// The answer to a call whose arguments did not read: the model must know nothing ran, and why.
const INVALID_ARGUMENTS_REPLY: &str = "the arguments of this call were not valid JSON - most likely cut by the output limit. \
Nothing was run. Write the file in parts: `write` the first part, then `edit` with an empty `old` to append each further \
part (a few dozen lines per call).";
/// What a compaction summary must hold.
const SUMMARY_INSTRUCTION: &str = "You summarize a work conversation so that the agent can carry on after its \
     context window is cleared. Write, in this order: the user's goal; the decisions made; what the work already \
     found, with file paths and the exact names and values that matter (functions, types, settings, identifiers); \
     the changes already made; the step in progress and the next steps. Never invent progress the conversation \
     does not show. Drop pleasantries. Return dense text, without preamble, in the language of the conversation.";
/// Margin reserved for the response when computing the context window.
pub const RESERVE_TOKENS: u32 = 8192;
/// Attempts on a transient error (network drop, 503, momentary quota).
const MAX_ATTEMPTS: usize = 3;
/// Initial wait between two attempts; it doubles on every failure.
const RETRY_BACKOFF: std::time::Duration = std::time::Duration::from_millis(600);
/// While a script holds the local engine stopped: how often the pause is looked at, and how
/// long before the call is tried anyway (an engine started again without lifting the pause).
const HOLD_POLL: std::time::Duration = if cfg!(test) { std::time::Duration::from_millis(20) } else { std::time::Duration::from_secs(2) };
const HOLD_RETRY_EVERY: std::time::Duration = if cfg!(test) { std::time::Duration::from_millis(400) } else { std::time::Duration::from_secs(30) };
/// Proportion of the usable budget beyond which the user is warned.
///
/// The reference is the **compaction point** (`window - reserve`), not the end of the window:
/// on a small-window model, compaction happens well before the window is full, and an alert
/// pegged to the window would never fire in time.
pub const COMPACTION_WARNING_RATIO: f32 = 0.85;
/// Approximate cost of a subagent's system instruction and its declared tools.
/// Used to estimate what it will actually receive, without having to build the request.
const SUBAGENT_SYSTEM_TOKENS: u32 = 1200;
/// Successive models tried within one turn before giving up. Without this bound, a fleet that
/// is entirely down would make the loop spin through every model on each iteration.
/// A pack's model made ready is not asked about again for this long (a step of a turn follows
/// another within seconds; the host's check costs a look at the servers).
const PACK_READY_FOR: std::time::Duration = std::time::Duration::from_secs(20);
/// A pack's model that could not start is tried again after this long.
const PACK_RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(300);
const MAX_MODEL_SWITCHES: usize = 4;

/// What the loop lets be seen. The interface subscribes to it; so do the tests.
#[derive(Debug, Clone, PartialEq)]
pub enum AgentEvent {
    /// A model was picked for this turn, with the reason when it is worth stating.
    ModelSelected { model: String, class: TaskClass, reason: Reason },
    Thinking(String),
    /// Reasoning is arriving during generation. Only its size is passed along: the full text
    /// follows in an [`AgentEvent::Thinking`], and the interface only needs to know the model is
    /// working. Without this signal, a model that thinks for a minute leaves the screen still and
    /// the user believes it is stuck.
    ThinkingDelta(usize),
    /// Text of the reasoning in progress, emitted only if the user asked to see it.
    ThinkingText(String),
    /// Timing of the call that just finished.
    CallStats(CallStats),
    /// The local server is busy with another request; this one waits its turn.
    Queued,
    Text(String),
    /// A tool is about to run.
    ToolStarted { name: String, summary: String },
    ToolFinished { name: String, summary: String, is_error: bool },
    /// What the tool that just finished gave back (its result, as the model reads it, and the
    /// media attached named): for the interfaces that show a call opened.
    ToolOutput { output: String },
    /// What the running tool printed since the last time (the shell), at most every 100 ms.
    ToolLive { chunk: String },
    /// Line diff of the file the tool that just finished changed (see `po_tools::diff`).
    ToolDiff { diff: String },
    /// An image the conversation shows: attached by the user, or read by a tool. The full path
    /// of the file, for the interfaces to show it (a thumbnail, a link that opens it).
    /// `generated`: made by the Studio (a job's `RESULT:` line), which it leads to.
    Image { path: String, generated: bool },
    /// The user refused the execution.
    ToolDenied { name: String, summary: String },
    /// The model asked the user a question, and the user answered.
    Asked { question: String, answer: String },
    /// A task was handed to a subagent. `background`: the main agent carries on without
    /// waiting for it.
    /// `card`: the subagent's id in the interfaces (its call's, see `SubagentJob::card`), which a
    /// line naming it leads to.
    Delegated { model: String, agent: String, task: String, background: bool, card: String },
    /// Response fragment that arrived during generation. The interface shows it immediately;
    /// the full text arrives afterwards in an [`AgentEvent::Text`].
    TextDelta(String),
    /// An attempt failed transiently; another will follow.
    Retrying { model: String, attempt: usize, error: String },
    /// A model is set aside for the session, and the rest will go through another.
    ModelDisabled { model: String, reason: String },
    /// The local engine of `model` was stopped on purpose by a script (`po hold`: a video
    /// generation has the card); the call waits for it instead of failing.
    ModelHeld { model: String, reason: String },
    /// It is back after a pause of `minutes`; the call went again.
    ModelBack { model: String, minutes: u64 },
    /// Information to display that is not a model response (fallback, quota).
    Notice(String),
    /// A compaction of the conversation, followed live: said when it starts, then every second
    /// while the summary is read and written (what it reached, for how long), then its result.
    /// `text` is the line to show as it stands. Seen: the only word of it came once it was over.
    Compaction { stage: CompactionStage, text: String },
    /// The task the user may have replayed by other models changed (offered, running, to
    /// compare, settled): see [`replay::desk`].
    Replay,
    /// A model of the session's pack takes a role: being started, ready, or not startable (the
    /// work then goes on with another).
    PackSwitch { role: pack::Role, model: String, stage: pack::SwitchStage },
    /// The context as the next request carries it, at each step of a turn: the gauge and its
    /// breakdown follow the work instead of waiting for the end of the turn.
    Context { used: u32, window: u32, breakdown: session::ContextBreakdown },
    /// The task goals changed within a turn (set, revised, or a check ran): the terminal and the
    /// phone update at once, instead of only between turns.
    Goals(Vec<(String, Option<bool>)>),
    /// Warning emitted when prompt approaches compaction threshold (shown as a notification above input).
    ContextWarning { pct: u32, left: u32, message: String },
    /// Clears any active context warning notification.
    ContextWarningCleared,
    /// Warning emitted when turn bounds are exceeded and Po chooses to go on (shown as a banner, not in chat).
    LoopWarning { message: String },
    /// Clears any active loop warning notification.
    LoopWarningCleared,
    TurnCompleted {
        usage: Usage,
        cost: f64,
        local_share: f64,
        /// Local compute seconds accumulated over the session. Zero when everything goes through the cloud.
        local_seconds: f64,
    },
}

/// Where a compaction stands (see [`AgentEvent::Compaction`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionStage {
    /// It starts: the first word of it.
    Started,
    /// It runs: the same line, updated.
    Running,
    /// It is over: the line says what it gave.
    Done,
}

/// A compaction as the interfaces see it while it runs.
struct CompactionLive {
    started: std::time::Instant,
    messages: usize,
    tokens: u32,
    window: u32,
    /// The model writing the summary, once one is asked.
    model: Option<String>,
    /// That model's identifier, when it was asked, whether it summarizes from its cache, and how
    /// long it should take (seconds; `None`: nothing measured to tell).
    asked: Option<(String, std::time::Instant, bool, Option<u64>)>,
    thinking_chars: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    text_chars: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl CompactionLive {
    fn new(messages: usize, tokens: u32, window: u32) -> Self {
        Self {
            started: std::time::Instant::now(),
            messages,
            tokens,
            window,
            model: None,
            asked: None,
            thinking_chars: Default::default(),
            text_chars: Default::default(),
        }
    }

    /// `model` is asked for the summary: from now on the line says how long it should take,
    /// from what the model's summaries took here before.
    fn ask(&mut self, model: &ModelSpec, cached: bool) {
        self.model = Some(model.display_name.clone());
        let expected = experience::of(&model.id).and_then(|m| m.summary_secs(u64::from(self.tokens), cached)).map(|s| s.round() as u64);
        self.asked = Some((model.id.clone(), std::time::Instant::now(), cached, expected));
    }

    /// The model's summary is in: what it took is kept, for the next estimate.
    fn learn(&self) {
        if let Some((id, since, cached, _)) = &self.asked {
            experience::record_summary(id, u64::from(self.tokens), since.elapsed().as_secs_f64(), *cached);
        }
    }

    /// The line as it stands, with how long it should take in all when that is known.
    fn text(&self) -> String {
        let line = self.line();
        let Some((_, since, _, Some(expected))) = &self.asked else { return line };
        let total = since.duration_since(self.started).as_secs() + expected;
        let secs = self.started.elapsed().as_secs();
        if secs <= total {
            format!("{line} {}", po_i18n::t!("agent.compaction.eta", total = short_duration(total)))
        } else {
            format!("{line} {}", po_i18n::t!("agent.compaction.over", total = short_duration(total)))
        }
    }

    /// The line as it stands: who sums up what, what was written, for how long.
    fn line(&self) -> String {
        use std::sync::atomic::Ordering::Relaxed;
        let secs = self.started.elapsed().as_secs();
        let thinking = self.thinking_chars.load(Relaxed);
        let text = self.text_chars.load(Relaxed);
        let tokens = short_tokens(self.tokens);
        match &self.model {
            None => po_i18n::t!(
                "agent.compaction.started",
                messages = self.messages,
                tokens = tokens,
                window = short_tokens(self.window),
                secs = secs
            ),
            Some(model) if thinking + text == 0 => {
                po_i18n::t!("agent.compaction.reading", model = model, messages = self.messages, tokens = tokens, secs = secs)
            }
            Some(model) if text == 0 => po_i18n::t!(
                "agent.compaction.thinking",
                model = model,
                written = short_tokens(thinking.div_ceil(4) as u32),
                secs = secs
            ),
            Some(model) => po_i18n::t!(
                "agent.compaction.writing",
                model = model,
                written = short_tokens(text.div_ceil(4) as u32),
                secs = secs
            ),
        }
    }

    /// The result line.
    fn done(&self, before: u32, after: u32) -> String {
        let secs = self.started.elapsed().as_secs();
        let (before, after) = (short_tokens(before), short_tokens(after));
        match &self.model {
            Some(model) => po_i18n::t!("agent.compaction.done", before = before, after = after, model = model, secs = secs),
            None => po_i18n::t!("agent.compaction.truncated", before = before, after = after, secs = secs),
        }
    }
}

/// Waits for a summary's answer, its fragments counted, and tells where it stands every second:
/// the summary of a long conversation takes minutes on a local model, the screen follows it.
async fn stream_followed(
    provider: &dyn Provider,
    request: &Completion,
    live: &CompactionLive,
    sink: &mut (impl FnMut(AgentEvent) + Send),
) -> Result<po_core::CompletionResponse, ProviderError> {
    use std::sync::atomic::Ordering::Relaxed;
    let (thinking, text) = (live.thinking_chars.clone(), live.text_chars.clone());
    let mut on_delta = move |delta: po_provider::Delta| match delta {
        po_provider::Delta::Thinking(t) => {
            thinking.fetch_add(t.len(), Relaxed);
        }
        po_provider::Delta::Text(t) => {
            text.fetch_add(t.len(), Relaxed);
        }
        _ => {}
    };
    let answer = provider.stream(request, &mut on_delta);
    tokio::pin!(answer);
    let mut beat = tokio::time::interval(std::time::Duration::from_secs(1));
    beat.tick().await;
    loop {
        tokio::select! {
            result = &mut answer => return result,
            _ = beat.tick() => sink(AgentEvent::Compaction { stage: CompactionStage::Running, text: live.text() }),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("{}", no_model_text(.0))]
    NoModel(String),
    #[error("{}", no_provider_text(.0))]
    NoProvider(String),
    #[error(transparent)]
    Provider(#[from] ProviderError),
}

fn no_model_text(what: &str) -> String {
    po_i18n::t!("agent.error.no_model", what = what)
}

fn no_provider_text(model: &str) -> String {
    po_i18n::t!("agent.error.no_provider", model = model)
}

/// Measurements of a model call, taken client-side: they apply to every server, including
/// those that publish no timing figures.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CallStats {
    /// Delay before the first fragment received (reasoning or text), in seconds. For a local
    /// model, this is mostly prompt reading.
    pub ttft: f64,
    /// Tokens generated per second, once the first fragment has arrived.
    pub generation_tok_s: f64,
    /// Prompt tokens actually read (excluding cache) per second of waiting.
    pub prefill_tok_s: f64,
    /// Prompt tokens served by the server's cache: read for free.
    pub cached_tokens: u64,
    pub completion_tokens: u64,
}

impl CallStats {
    pub fn measure(ttft: f64, generation_secs: f64, usage: &Usage) -> Self {
        let rate = |tokens: u64, secs: f64| {
            if tokens > 0 && secs >= 0.05 { (tokens as f64 / secs * 10.0).round() / 10.0 } else { 0.0 }
        };
        Self {
            ttft,
            generation_tok_s: rate(usage.output_tokens, generation_secs),
            prefill_tok_s: rate(usage.input_tokens, ttft),
            cached_tokens: usage.cache_read_tokens,
            completion_tokens: usage.output_tokens,
        }
    }

    /// Readable line, or `None` when there is nothing meaningful to say (a tiny response:
    /// a speed computed over a few tokens would be noise).
    pub fn summary(&self) -> Option<String> {
        if self.completion_tokens < 8 || self.generation_tok_s <= 0.0 {
            return None;
        }
        let mut parts = vec![
            format!("{:.1} tok/s", self.generation_tok_s),
            po_i18n::t!("agent.stats.first_token", secs = format!("{:.1}", self.ttft)),
        ];
        if self.cached_tokens > 0 {
            parts.push(po_i18n::t!("agent.stats.cached", n = self.cached_tokens));
        }
        Some(parts.join(" · "))
    }
}

/// Who decides whether to allow a tool call that is subject to the user.
#[async_trait]
pub trait Approver: Send + Sync {
    async fn approve(&self, tool: &str, input: &Value) -> bool;
}

/// Accepts everything not explicitly forbidden. Meant for non-interactive runs; the hard
/// ban (`Permission::Deny`) is still enforced.
pub struct AutoApprove;

#[async_trait]
impl Approver for AutoApprove {
    async fn approve(&self, _tool: &str, _input: &Value) -> bool {
        true
    }
}

/// Refuses everything that asks for approval. Useful for a read-only session.
pub struct ReadOnly;

#[async_trait]
impl Approver for ReadOnly {
    async fn approve(&self, _tool: &str, _input: &Value) -> bool {
        false
    }
}

/// Declaration of the delegation tool. It is not in the registry because it does not act on
/// the disk: it restarts the loop on a subagent, which only the agent can do.
///
/// The subagent list is part of the declaration: it only changes with the profiles, not from
/// one turn to the next, so the prefix sent to the model stays stable for the cache.
/// `background` is only offered if the server can actually run a subagent alongside the main
/// agent: promising parallelism that does not exist would make it wait in silence.
fn task_tool_spec(profiles: &[Profile], parallel: usize, background: bool) -> ToolSpec {
    let mut catalog = String::new();
    for p in profiles {
        catalog.push_str(&format!("\n- {} ({}): {}", p.name, p.tools.model_label(), p.description));
    }
    let mut description = format!(
        "Hands a self-contained task to a subagent. The subagent does not see the conversation: \
         describe the whole task (files, context, expected result). Several `task` calls in the \
         same response run in parallel, up to {parallel} at a time.\nSubagents:{catalog}"
    );
    let mut properties = json!({
        "agent": {
            "type": "string",
            "enum": profiles.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            "description": "Subagent to hand the task to"
        },
        "task": {"type": "string", "description": "Complete, self-contained instruction"},
        "resume": {"type": "string", "description": "Only after a subagent failed: the id its report gave, to go on from its conversation"}
    });
    if background {
        description.push_str(
            "\nWith `background: true`, you continue your work without waiting: the result will be \
             delivered to you as soon as it is ready.",
        );
        properties["background"] = json!({
            "type": "boolean",
            "description": "Do not wait for the result before continuing"
        });
    }
    ToolSpec::new(
        "task",
        description,
        json!({"type": "object", "properties": properties, "required": ["agent", "task"]}),
    )
}

/// Role matching the old `class` parameter, still present in saved sessions and in models that
/// learned it.
fn legacy_role(class: &str) -> &'static str {
    match class {
        "edit" => "builder",
        "test" => "verifier",
        "review" => "reviewer",
        "summarize" => "summarizer",
        _ => "explorer",
    }
}

/// Progress line of a subagent ("Progress: …"; the old French "En cours : …" is still accepted),
/// without its prefix or formatting.
pub fn progress_line(line: &str) -> Option<&str> {
    let line = line.trim().trim_start_matches(['*', '_', '-', '>', ' ']);
    let strip_ci = |prefix: &str| {
        line.get(..prefix.len()).filter(|head| head.eq_ignore_ascii_case(prefix)).map(|_| &line[prefix.len()..])
    };
    let rest = strip_ci("Progress").or_else(|| strip_ci("En cours"))?;
    let rest = rest.trim_start_matches(['*', '_', ' ']).strip_prefix(':')?;
    let rest = rest.trim_matches(['*', '_', ' ']);
    (!rest.is_empty()).then_some(rest)
}

/// Media a model can read, according to its capabilities.
fn media_of(capabilities: &po_core::Capabilities) -> po_tools::Media {
    po_tools::Media { image: capabilities.vision, video: capabilities.video, audio: capabilities.audio, watch_video: false }
}

/// Tool results, followed by the media they attach (an image read by `read`): a tool result
/// carries only text on most servers, so the media goes alongside, announced.
fn result_blocks(outcomes: &[ToolOutcome]) -> Vec<ContentBlock> {
    let mut blocks: Vec<ContentBlock> = outcomes.iter().map(ToolOutcome::to_block).collect();
    let media: Vec<ContentBlock> = outcomes.iter().flat_map(|o| o.attachments.iter().cloned()).collect();
    if !media.is_empty() {
        blocks.push(ContentBlock::text("[Files attached by the tool results above, in order]"));
        blocks.extend(media);
    }
    blocks
}

/// A subagent's text without its progress lines.
fn without_progress_lines(text: &str) -> String {
    text.lines().filter(|l| progress_line(l).is_none()).collect::<Vec<_>>().join("\n").trim().to_owned()
}

/// First useful line of a reply, stripped of what a model readily adds to it (quotes,
/// "Title:", formatting). `None` if nothing is usable.
pub fn clean_title(raw: &str) -> Option<String> {
    let line = raw.lines().map(str::trim).find(|l| !l.is_empty())?;
    let ornament = |c: char| matches!(c, '"' | '«' | '»' | '*' | '`' | '\'' | '.' | '#');
    let line = line.trim_matches(ornament).trim();
    let line = ["Title:", "Title :", "Titre :", "Titre:"].iter().find_map(|p| line.strip_prefix(p)).unwrap_or(line);
    let title: String = line
        .trim()
        .trim_matches(ornament)
        .trim()
        .chars()
        .take(60)
        .collect();
    (!title.is_empty()).then_some(title)
}

/// Key of the server serving a model: slots are counted per server, not per model.
/// Puts a conversation's server cache aside and back: on a single-slot server, another
/// conversation (a subagent, Po Labs) using the slot would otherwise make it read again in full.
#[async_trait]
pub trait Parking: Send + Sync {
    /// Saves what the slot holds as the conversation `key`.
    async fn park(&self, key: &str) -> bool;
    /// Loads the conversation `key` back into the slot; false when there was nothing to load.
    async fn unpark(&self, key: &str) -> bool;
    /// Drops what was saved for `key`: the conversation was cleared, compacted or closed.
    fn forget(&self, key: &str);
}

/// Below this many tokens, reading the conversation again is quick: no parking.
const PARK_MIN_TOKENS: u32 = 4000;

/// Time between two saves of the conversation in the course of one long turn.
const PARK_DURING_TURN: std::time::Duration = std::time::Duration::from_secs(300);

fn endpoint_key(model: &ModelSpec) -> String {
    match &model.origin {
        po_core::Origin::Local { endpoint, .. } => endpoint.clone(),
        other => other.label().to_owned(),
    }
}

/// A plan the user launched from plan mode.
#[derive(Debug, Clone)]
struct PlanStart {
    path: std::path::PathBuf,
    /// The plan as the model wrote it (the file, edited by the user, wins).
    written: String,
    mode: WorkMode,
}

/// What a subagent is doing, as it goes, to display apart from the conversation.
/// `id` is that of the `task` call that launched it.
#[derive(Debug, Clone, PartialEq)]
pub enum SubagentUpdate {
    Started {
        id: String,
        agent: String,
        model: String,
        task: String,
        background: bool,
    },
    /// Reasoning fragment.
    Thinking {
        id: String,
        text: String,
    },
    /// Produced text fragment.
    Text { id: String, text: String },
    Tool { id: String, name: String, summary: String },
    ToolDone { id: String, name: String, ok: bool },
    /// Paused with the main agent; a new `Started` for the same id resumes it.
    Paused { id: String },
    Finished { id: String, ok: bool },
}

pub type SubagentMonitor = tokio::sync::mpsc::UnboundedSender<SubagentUpdate>;

/// A tool's result as an interface shows it opened: its text, then the media it attached, by
/// kind (their bytes are the model's business).
pub fn tool_output(outcome: &po_core::ToolOutcome) -> String {
    let mut out = outcome.content.clone();
    for block in &outcome.attachments {
        if let po_core::ContentBlock::Image { media_type, data } = block {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&format!("[{media_type} · {} KB]", data.len() * 3 / 4 / 1024));
        }
    }
    out
}

/// A task handed to a subagent, ready to go: it borrows nothing from the agent, so several can
/// run at the same time, or in the background.
struct SubagentJob {
    call_id: String,
    /// The card the interfaces show it in: its own call's id, or, taken up again after it failed,
    /// that of the run it goes on from.
    card: String,
    agent: String,
    /// The kind of task it is (see [`pack::Role`]): what its model's reliability is counted for.
    role: pack::Role,
    model: ModelSpec,
    provider: Arc<dyn Provider>,
    registry: Registry,
    ctx: ToolContext,
    approver: Arc<dyn Approver>,
    approvals: Arc<tokio::sync::Mutex<()>>,
    work_mode: WorkModeHandle,
    settings: SessionSettings,
    system: String,
    /// Tools declared to the model. On the session's server, these are the main agent's, byte
    /// for byte: the request prefix is then already cached.
    tools: Vec<ToolSpec>,
    /// Tools the subagent is allowed to run; `None`: all those of the registry.
    allowed: Option<Vec<String>>,
    task: String,
    monitor: Option<SubagentMonitor>,
    /// The main agent's pause flag: a subagent the main agent waits for stops with it, at its
    /// own next safe point. `None` for a background subagent.
    pause: Option<Arc<AtomicBool>>,
    /// The conversation of a subagent paused earlier, to go on from.
    resume_from: Option<Vec<Message>>,
    /// Where its conversation is kept after each step: an interruption or a crash does not lose
    /// what it did.
    progress: SubagentProgress,
}

/// Each running subagent's conversation as of its last step, by the `task` call it answers;
/// also written to `dir` (one file per call), so that it survives the process.
#[derive(Clone, Default)]
pub struct SubagentProgress {
    running: Arc<std::sync::Mutex<HashMap<String, Vec<Message>>>>,
    dir: Option<std::path::PathBuf>,
}

impl SubagentProgress {
    fn file(&self, call_id: &str) -> Option<std::path::PathBuf> {
        // A call id is the model's: only what can be a file name.
        let safe: String = call_id.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect();
        (!safe.is_empty()).then(|| self.dir.as_ref().map(|d| d.join(format!("{safe}.json")))).flatten()
    }

    fn keep(&self, call_id: &str, messages: &[Message]) {
        self.running.lock().unwrap_or_else(|e| e.into_inner()).insert(call_id.to_owned(), messages.to_vec());
        if let (Some(path), Ok(json)) = (self.file(call_id), serde_json::to_string(messages)) {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let temporary = path.with_extension("json.tmp");
            if std::fs::write(&temporary, json).is_ok() {
                let _ = std::fs::rename(&temporary, &path);
            }
        }
    }

    fn done(&self, call_id: &str) {
        self.running.lock().unwrap_or_else(|e| e.into_inner()).remove(call_id);
        if let Some(path) = self.file(call_id) {
            let _ = std::fs::remove_file(path);
        }
    }

    fn get(&self, call_id: &str) -> Option<Vec<Message>> {
        self.running.lock().unwrap_or_else(|e| e.into_inner()).get(call_id).cloned()
    }

    /// A subagent that failed: its conversation is kept under its call, to be read again or
    /// taken up by another subagent (`task` with `resume`), instead of being lost with it.
    fn keep_failed(&self, call_id: &str, messages: &[Message]) {
        self.running.lock().unwrap_or_else(|e| e.into_inner()).remove(call_id);
        if let (Some(path), Ok(json)) = (self.file(&format!("failed-{call_id}")), serde_json::to_string(messages)) {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&path, json);
        }
        if let Some(path) = self.file(call_id) {
            let _ = std::fs::remove_file(path);
        }
    }

    /// The conversation of a subagent that failed, kept by `keep_failed`.
    fn failed(&self, call_id: &str) -> Option<Vec<Message>> {
        serde_json::from_str(&std::fs::read_to_string(self.file(&format!("failed-{call_id}"))?).ok()?).ok()
    }

    /// The conversation a subagent left on disk (a process that ended abruptly).
    fn on_disk(&self, call_id: &str) -> Option<Vec<Message>> {
        serde_json::from_str(&std::fs::read_to_string(self.file(call_id)?).ok()?).ok()
    }
}

/// Saves the session as it stands (given the agent): at each safe point of a turn.
pub type Checkpoint = Arc<dyn Fn(&Agent) + Send + Sync>;

/// What an interruption left of a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interrupted {
    /// Calls were under way (subagents among them): the turn is kept paused, each subagent with
    /// its conversation, and goes on where it stopped.
    Resumable,
    /// The history is whole (the answer was written): nothing to undo.
    Complete,
    /// The model had not answered yet: there is nothing to keep.
    Nothing,
}

struct SubagentResult {
    outcome: ToolOutcome,
    agent: String,
    model: ModelSpec,
    /// Usage of each call, with its duration: charged to the session on return.
    calls: Vec<(Usage, f64)>,
    /// Paused before finishing: its conversation so far, to resume from.
    paused: Option<Vec<Message>>,
    /// Its conversation as it ended: what a replay's comparison shows of it.
    transcript: Vec<Message>,
}

/// A task offered for a replay: where its starting point was copied, before it ran. Dropped (the
/// task settled, or the turn interrupted), the offer goes and the copies with it.
struct ReplayBase {
    index: usize,
    call_id: String,
    role: pack::Role,
    dir: std::path::PathBuf,
}

impl Drop for ReplayBase {
    fn drop(&mut self) {
        replay::desk().close(&self.call_id);
        let _ = std::fs::remove_dir_all(&self.dir);
        po_tools::checkpoint::set_apart(&self.dir, false);
    }
}

/// A run of a task replayed: by whom, in which copy, how it ended.
struct ReplayRun {
    name: String,
    dir: Option<std::path::PathBuf>,
    result: SubagentResult,
    seconds: u64,
}

/// What a result to compare shows: the files it changed, the diff, what it did and said.
fn replay_preview(changes: &[po_tools::replica::Change], result: &SubagentResult) -> String {
    let mut text = String::new();
    if changes.is_empty() {
        text.push_str(po_i18n::t!("replay.preview.none"));
    } else {
        text.push_str(po_i18n::t!("replay.preview.files"));
        for change in changes {
            let mark = match change.kind {
                po_tools::replica::ChangeKind::Added => '+',
                po_tools::replica::ChangeKind::Deleted => '-',
                po_tools::replica::ChangeKind::Modified => '~',
            };
            text.push_str(&format!("
 {mark} {} (+{} -{})", change.path, change.added, change.removed));
        }
    }
    let calls: Vec<String> = result
        .transcript
        .iter()
        .flat_map(|m| m.content.iter())
        .filter_map(|block| match block {
            ContentBlock::ToolUse { name, input, .. } => {
                let target = ["path", "file_path", "command", "pattern", "query"]
                    .iter()
                    .find_map(|k| input.get(*k).and_then(Value::as_str))
                    .unwrap_or("");
                let target: String = target.lines().next().unwrap_or("").chars().take(60).collect();
                Some(if target.is_empty() { name.clone() } else { format!("{name} {target}") })
            }
            _ => None,
        })
        .collect();
    if !calls.is_empty() {
        text.push_str(&format!("

{}", po_i18n::t!("replay.preview.calls")));
        for call in calls.iter().take(12) {
            text.push_str(&format!("
 · {call}"));
        }
        if calls.len() > 12 {
            text.push_str(&format!("
 · … (+{})", calls.len() - 12));
        }
    }
    text.push_str(&format!("

{}
", po_i18n::t!("replay.preview.result")));
    let said: String = result.outcome.content.trim().chars().take(1500).collect();
    text.push_str(&said);
    let diff: Vec<&str> = changes.iter().flat_map(|c| c.diff.lines()).take(60).collect();
    if !diff.is_empty() {
        text.push_str("

");
        text.push_str(&diff.join("
"));
    }
    text
}

/// A subagent paused with the main agent, waiting to go on: the `task` call it answers, and its
/// conversation word for word. Saved with the session, so it resumes even after a restart.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PausedSubagent {
    pub call_id: String,
    pub input: Value,
    pub messages: Vec<Message>,
}

/// The slots of a server shared by several sessions (the user's and Po Labs, side by side): who
/// holds what, seen by all at once. A session's turn holds one while it generates; each subagent
/// holds one while it works. The first to ask for a free slot gets it, and the others see it taken.
#[derive(Debug, Default)]
pub struct SlotLedger {
    used: std::sync::Mutex<HashMap<String, usize>>,
}

impl SlotLedger {
    /// Slots of the server at `endpoint` held right now, by every session.
    pub fn used(&self, endpoint: &str) -> usize {
        self.used.lock().map(|m| m.get(endpoint).copied().unwrap_or(0)).unwrap_or(0)
    }

    /// Takes a slot of the server at `endpoint`, until the guard is dropped.
    pub fn take(self: &Arc<Self>, endpoint: &str) -> SlotGuard {
        if let Ok(mut map) = self.used.lock() {
            *map.entry(endpoint.to_owned()).or_insert(0) += 1;
        }
        SlotGuard { ledger: self.clone(), endpoint: endpoint.to_owned() }
    }
}

/// A slot held in a [`SlotLedger`], given back when dropped.
#[derive(Debug)]
pub struct SlotGuard {
    ledger: Arc<SlotLedger>,
    endpoint: String,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.ledger.used.lock()
            && let Some(count) = map.get_mut(&self.endpoint)
        {
            *count = count.saturating_sub(1);
        }
    }
}

/// Stands for the result of a paused subagent until it finishes. Never read by the model: the
/// turn is paused, and the real result replaces it before the next call.
const SUBAGENT_PAUSED: &str = "[subagent paused by the user; its result comes when it resumes]";

/// Where the profile chosen with `/profile` sits in the system prompt.
const ROLE_START: &str = "\n\n# Profile: ";
const ROLE_END: &str = "\n# End of profile";

struct BackgroundJob {
    label: String,
    agent: String,
    endpoint: String,
    handle: tokio::task::JoinHandle<SubagentResult>,
}

/// A request for a mechanical answer: no thinking on a local model (see `Agent::quick_job`). A
/// cloud model keeps its settings: its API decides, and Po sends it no level.
fn quick_request(mut request: Completion) -> Completion {
    if request.model.origin.is_local() {
        request.reasoning_effort = Some("none".into());
        request.thinking_tokens = None;
    }
    request
}

/// Applies the session settings to a request.
///
/// A setting the user chose for the session wins; otherwise the defaults given for the model
/// (its profile, when Po started it) apply; otherwise the server decides.
fn apply_settings(settings: &SessionSettings, mut request: Completion) -> Completion {
    let defaults = settings.model_defaults.get(&request.model.id);
    let effective = SessionSettings {
        reasoning_effort: settings.reasoning_effort.clone().or_else(|| defaults.and_then(|d| d.reasoning_effort.clone())),
        temperature: settings.temperature.or_else(|| defaults.and_then(|d| d.temperature)),
        thinking_budget: settings.thinking_budget,
        ..SessionSettings::default()
    };
    request.reasoning_effort = effective.reasoning_effort.clone();
    // Only a local server gets a budget: on a cloud API, `thinking_tokens` would switch
    // extended thinking on for every request.
    if request.model.origin.is_local() {
        request.thinking_tokens = effective.thinking_budget(request.model.context_window);
    }
    if effective.temperature.is_some() {
        request.temperature = effective.temperature;
    }
    if let Some(defaults) = defaults {
        request.top_p = defaults.top_p.or(request.top_p);
        request.top_k = defaults.top_k.or(request.top_k);
        request.min_p = defaults.min_p.or(request.min_p);
        request.repeat_penalty = defaults.repeat_penalty.or(request.repeat_penalty);
        if let Some(max) = defaults.max_output_tokens {
            request.max_output_tokens = max.min(request.model.context_window.max(1024));
        }
        // Always at the same place and the same for the model: a server's prompt cache keeps it.
        if let Some(system) = defaults.system.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            request.system.push_str("\n\n# Instructions for this model\n");
            request.system.push_str(system);
        }
    }
    request
}

/// What a prompt weighs on `model`'s window: what remains for the answer. The caller counts
/// history, system, tool declarations - and the overhead the server already reported, which the
/// estimate cannot see on its own.
fn room_for(model: &ModelSpec, prompt: u32) -> u32 {
    model.headroom(prompt)
}

/// Fits a request into `room`: what the model's window has left once its prompt is counted.
///
/// A server asked for more than it holds does not refuse the request - it truncates the reply in
/// the middle of a tool call, which comes back with half a JSON (observed on Strata: prompt
/// 127,166 of a 131,072 window, `max_tokens` cut to 3,898, three quarters of it spent reasoning,
/// under a thousand tokens left for the call being written). Asking for the real room, and keeping
/// a floor for the answer *inside* the reasoning budget, is what lets a long session keep working.
fn fit_request(model: &ModelSpec, room: u32, mut request: Completion) -> Completion {
    let window = model.context_window.max(1024);
    request.max_output_tokens = request.max_output_tokens.clamp(1, window);
    if room == 0 {
        return request; // nothing left to give: the compaction upstream is what must act
    }
    request.max_output_tokens = request.max_output_tokens.min(room.max(MIN_ANSWER_TOKENS));

    if let Some(budget) = request.thinking_tokens {
        // Reasoning counts in the same budget as the answer: a budget as large as the cap leaves
        // no room for the reply. Keep the answer its minimum, and let reasoning have the rest.
        let ceiling = request.max_output_tokens.saturating_sub(MIN_ANSWER_TOKENS);
        request.thinking_tokens = Some(budget.min(ceiling).max(MIN_THINKING_TOKENS.min(request.max_output_tokens)));
    }
    request
}

/// Makes a subagent work until it hands control back.
/// What a subagent did, for the main agent: each call with how it ended, then its last words.
fn subagent_digest(messages: &[Message]) -> String {
    let mut lines = Vec::new();
    let mut last_text = String::new();
    for message in messages.iter().skip(1) {
        for block in &message.content {
            match block {
                ContentBlock::ToolUse { name, input, .. } => {
                    let arg = ["command", "path", "pattern", "query", "url"]
                        .iter()
                        .find_map(|k| input.get(k).and_then(Value::as_str))
                        .unwrap_or("");
                    let arg: String = arg.chars().take(100).collect();
                    lines.push(format!("- {name} {arg}"));
                }
                ContentBlock::ToolResult { content, is_error, .. } => {
                    let first: String = content.lines().next().unwrap_or("").chars().take(120).collect();
                    if let Some(last) = lines.last_mut() {
                        last.push_str(&format!(" -> {}{first}", if *is_error { "error: " } else { "" }));
                    }
                }
                ContentBlock::Text { text } if message.role == po_core::Role::Assistant && !text.trim().is_empty() => {
                    last_text = text.trim().to_owned();
                }
                _ => {}
            }
        }
    }
    if lines.len() > 40 {
        let cut = lines.len() - 40;
        lines.drain(..cut);
        lines.insert(0, format!("(the first {cut} calls are left out)"));
    }
    if lines.is_empty() {
        lines.push("(no tool call)".to_owned());
    }
    if !last_text.is_empty() {
        let short: String = last_text.chars().take(1500).collect();
        lines.push(format!("Its last words: {short}"));
    }
    lines.join("\n")
}

/// A subagent handed its task, as the interfaces show it: one taken up again after it failed is
/// the same subagent going on, not a new one in the conversation.
fn delegated(sink: &mut (impl FnMut(AgentEvent) + Send), job: &SubagentJob, task: String, background: bool) {
    if job.card != job.call_id {
        sink(AgentEvent::Notice(po_i18n::t!("agent.notice.subagent_goes_on", agent = job.agent)));
        return;
    }
    sink(AgentEvent::Delegated { model: job.model.display_name.clone(), agent: job.agent.clone(), task, background, card: job.card.clone() });
}

async fn run_subagent(job: SubagentJob) -> SubagentResult {
    let SubagentJob {
        call_id,
        card,
        agent,
        role,
        model,
        provider,
        registry,
        mut ctx,
        approver,
        approvals,
        work_mode,
        settings,
        system,
        tools,
        allowed,
        task,
        monitor,
        pause,
        resume_from,
        progress,
    } = job;
    let notify = |update: SubagentUpdate| {
        if let Some(monitor) = &monitor {
            let _ = monitor.send(update);
        }
    };
    let mut sub = Session::new(system);
    match resume_from {
        Some(messages) => sub.messages = messages,
        None => sub.push(Message::user(task)),
    }
    progress.keep(&call_id, &sub.messages);
    let mut calls = Vec::new();
    let mut last_text = String::new();
    // Its tool calls, and those failed by its doing: what its model's reliability counts.
    let (mut tool_calls, mut tool_faults) = (0u64, 0u64);
    // A failure does not lose what the subagent did: the main agent reads what it did and what
    // it got, and its conversation is kept for another subagent to go on from (`resume`).
    let fail = |text: String, messages: &[Message], calls: Vec<(Usage, f64)>, agent: String, model: ModelSpec| {
        progress.keep_failed(&call_id, messages);
        let report = format!(
            "{text}\n\nWhat it did before failing:\n{}\n\nIts conversation is kept: call `task` again with the same agent and `resume: \"{call_id}\"` to have a subagent go on from there, or do the rest yourself.",
            subagent_digest(messages)
        );
        SubagentResult { outcome: ToolOutcome::error(&call_id, report), agent, model, calls, paused: None, transcript: messages.to_vec() }
    };

    for step in 0..TURN_STEPS {
        // Paused with the main agent: stop after the tools of the step just done, keeping the
        // conversation as it is.
        if step > 0 && pause.as_ref().is_some_and(|p| p.load(Ordering::Relaxed)) {
            notify(SubagentUpdate::Paused { id: card.clone() });
            // The paused turn holds it now, saved with the session.
            progress.done(&call_id);
            return SubagentResult {
                outcome: ToolOutcome::ok(&call_id, SUBAGENT_PAUSED),
                agent,
                model,
                calls,
                paused: Some(sub.messages),
                transcript: Vec::new(),
            };
        }
        let tools_size = session::tools_tokens(&tools);
        let prompt = sub.request_tokens(&model.id, tools_size);
        let counted = sub.counted_tokens(tools_size);
        let request = fit_request(
            &model,
            room_for(&model, prompt),
            apply_settings(&settings, Completion::new(model.clone(), sub.system.clone(), sub.messages.clone()))
                .with_tools(tools.clone()),
        );
        let started = std::time::Instant::now();
        // Streamed when possible: the interface shows the subagent writing live.
        let result = if monitor.is_some() && provider.supports_streaming() {
            let id = card.clone();
            let monitor = monitor.clone();
            provider
                .stream(&request, &mut |delta| {
                    let update = match delta {
                        po_provider::Delta::Text(text) => SubagentUpdate::Text { id: id.clone(), text },
                        po_provider::Delta::Thinking(text) => SubagentUpdate::Thinking { id: id.clone(), text },
                        _ => return,
                    };
                    if let Some(monitor) = &monitor {
                        let _ = monitor.send(update);
                    }
                })
                .await
        } else {
            provider.complete(&request).await
        };
        let response = match result {
            Ok(value) => value,
            Err(err) => {
                notify(SubagentUpdate::Finished { id: card.clone(), ok: false });
                reliability::record_run(&model.id, role, false, tool_calls, tool_faults);
                return fail(format!("subagent {agent}: {err}"), &sub.messages, calls, agent, model);
            }
        };
        calls.push((response.usage, started.elapsed().as_secs_f64()));
        // The subagent keeps its own figures: its window is its own, and so is the model's markup,
        // so the next step of *this* subagent is sized from what *this* subagent measured.
        let measured = response.usage.prompt_total();
        if measured > 0 {
            sub.note_prompt_size(&model.id, measured.min(u32::MAX as u64) as u32, counted);
        }

        // Progress lines are for the screen, not for the main agent.
        let text = without_progress_lines(&response.message.visible_text());
        if !text.is_empty() {
            last_text = text;
        }
        let wants_tools = response.wants_tools();
        sub.push(response.message.clone());
        if !wants_tools {
            break;
        }

        let names: HashMap<String, String> =
            response.message.tool_uses().map(|(i, n, _)| (i.to_owned(), n.to_owned())).collect();
        let mut outcomes = Vec::new();
        for (tool_id, name, input) in response
            .message
            .tool_uses()
            .map(|(i, n, v)| (i.to_owned(), n.to_owned(), v.clone()))
            .collect::<Vec<_>>()
        {
            if name == "task" || name == orchestrate::TOOL {
                outcomes.push(ToolOutcome::error(&tool_id, "a subagent does not delegate in turn: do the task yourself"));
                continue;
            }
            if name == "question" {
                outcomes.push(ToolOutcome::error(
                    &tool_id,
                    "a subagent does not ask the user questions: finish, and put your question in your result \
                     for the main agent",
                ));
                continue;
            }
            if input.get(po_core::tool::INVALID_ARGUMENTS).is_some() {
                outcomes.push(ToolOutcome::error(&tool_id, INVALID_ARGUMENTS_REPLY));
                continue;
            }
            if allowed.as_ref().is_some_and(|list| !list.contains(&name)) {
                outcomes.push(ToolOutcome::error(
                    &tool_id,
                    format!("\"{name}\" is not allowed for subagent {agent} (read-only): return your result without modifying anything"),
                ));
                continue;
            }
            notify(SubagentUpdate::Tool { id: card.clone(), name: name.clone(), summary: summarize_call(&name, &input) });
            let tool_name = name.clone();
            // A file written outside the workspace: the user decides, as for the main agent,
            // instead of a refusal the subagent cannot get past. The folder opens for this call.
            if matches!(name.as_str(), "edit" | "write") && input.get("path").and_then(Value::as_str).is_some_and(is_network_path) {
                notify(SubagentUpdate::ToolDone { id: card.clone(), name: tool_name, ok: false });
                outcomes.push(ToolOutcome::error(&tool_id, NETWORK_PATH_REFUSED));
                continue;
            }
            let mut input = input;
            let mut opened: Option<std::path::PathBuf> = None;
            if matches!(name.as_str(), "edit" | "write")
                && work_mode.get().gate() != Gate::Refuse
                && let Some((dir, target)) = outside_target(&ctx.workspace, &input)
            {
                let mut shown = input.clone();
                shown["path"] = Value::String(target.display().to_string());
                let label = po_i18n::t!("agent.display.subagent_outside_write", name = name, agent = agent);
                let granted = {
                    let _turn = approvals.lock().await;
                    approver.approve(&label, &shown).await
                };
                if !granted {
                    notify(SubagentUpdate::ToolDone { id: card.clone(), name: tool_name, ok: false });
                    outcomes.push(ToolOutcome::error(&tool_id, USER_REFUSED));
                    continue;
                }
                ctx.workspace.allow_write(&dir);
                input = shown;
                opened = Some(dir);
            }
            let outcome = match registry.get(&name).map(|tool| if opened.is_some() { Permission::Allow } else { tool.permission(&input) }) {
                Some(Permission::Deny) => {
                    ToolOutcome::error(&tool_id, SECURITY_REFUSED)
                }
                // Approval is requested from the user as for the main agent, one request at a
                // time: several subagents in parallel must not stack their questions.
                Some(Permission::Ask) if work_mode.get().gate() == Gate::Refuse => {
                    ToolOutcome::error(&tool_id, work_mode::PLAN_REFUSAL)
                }
                Some(Permission::Ask) => {
                    let label = po_i18n::t!("agent.display.subagent_tool", name = name, agent = agent);
                    let always = registry.get(&name).is_some_and(|tool| tool.always_ask(&input));
                    let granted = (work_mode.get().gate() == Gate::Allow && !always) || {
                        let _turn = approvals.lock().await;
                        approver.approve(&label, &input).await
                    };
                    if granted {
                        registry.dispatch(&tool_id, &name, input, &ctx).await
                    } else {
                        ToolOutcome::error(&tool_id, USER_REFUSED)
                    }
                }
                _ => registry.dispatch(&tool_id, &name, input, &ctx).await,
            };
            if let Some(dir) = opened {
                ctx.workspace.forbid_write(&dir);
            }
            notify(SubagentUpdate::ToolDone { id: card.clone(), name: tool_name, ok: !outcome.is_error });
            outcomes.push(outcome);
        }
        for outcome in &outcomes {
            tool_calls += 1;
            if model_fault(names.get(&outcome.tool_use_id).map_or("", String::as_str), outcome) {
                tool_faults += 1;
            }
        }
        sub.push(Message::tool_results(result_blocks(&outcomes)));
        // A whole step: what an interruption keeps, and what a restart resumes from.
        progress.keep(&call_id, &sub.messages);
    }

    progress.done(&call_id);
    notify(SubagentUpdate::Finished { id: card.clone(), ok: !last_text.is_empty() });
    reliability::record_run(&model.id, role, !last_text.is_empty(), tool_calls, tool_faults);
    if last_text.is_empty() {
        return fail(format!("subagent {agent} produced no result"), &sub.messages, calls, agent, model);
    }
    let outcome = ToolOutcome::ok(&call_id, last_text).with_display(po_i18n::t!("agent.display.subagent", agent = agent, model = model.display_name));
    SubagentResult { outcome, agent, model, calls, paused: None, transcript: sub.messages }
}

/// Settings changeable mid-session, applied to every request. Saved with the session:
/// resuming a conversation resumes it with the settings it was given.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SessionSettings {
    /// Reasoning level requested from local servers. Changing it mid-session alters the
    /// prompt template on the server side: the cache is then reread once.
    pub reasoning_effort: Option<String>,
    /// Imposed temperature; `None` leaves the server's settings.
    pub temperature: Option<f32>,
    /// Acceptance criteria. As long as there are some, each turn ends with a check made by the
    /// model itself, in the same conversation - hence on the already warm cache.
    pub criteria: Vec<String>,
    /// Show the reasoning as it comes, rather than a mere counter.
    pub show_thinking: bool,
    /// Most tokens a local model may think per reply. `None` derives it from the reasoning
    /// level and the context window (see [`SessionSettings::thinking_budget`]); `Some(0)`
    /// lifts the cap and leaves the server's own.
    pub thinking_budget: Option<u32>,
    /// Work mode (plan, builder, bypass), kept so that a restart does not change it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_mode: Option<String>,
    /// The model pinned with `/model`: a resumed session answers with it again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The model of the last turn: a session opened from the phone starts with it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_model: Option<String>,
    /// The pack the session works with (see [`pack`]): a resumed session takes it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<String>,
    /// The profile (`/profile`) the session works with: a resumed session takes it again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Sampling defaults of each model, by its identifier: what its profile asks for when Po
    /// started it. Not saved with the session - they belong to the model, and are given again
    /// when it is started.
    #[serde(skip)]
    pub model_defaults: HashMap<String, ModelDefaults>,
}

/// What a model's profile asks of each request, unless the session says otherwise.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelDefaults {
    pub temperature: Option<f32>,
    pub reasoning_effort: Option<String>,
    pub top_p: Option<f32>,
    pub top_k: Option<u32>,
    pub min_p: Option<f32>,
    pub repeat_penalty: Option<f32>,
    pub max_output_tokens: Option<u32>,
    /// Instructions of the model's own, after the system prompt.
    pub system: Option<String>,
}

impl SessionSettings {
    /// Thinking budget sent to a local server, per reply.
    ///
    /// Without one, a server derives it from `max_tokens`: Strata leaves the answer a quarter
    /// and lets the model think up to 24,576 tokens of a 32,768 cap - each step of an agentic
    /// turn, on a window of 131,072. Observed: five steps were enough to fill the context, and
    /// a Po Labs session spent its whole window thinking. The defaults follow the usual tiers
    /// (Anthropic's `budget_tokens`, Gemini's `thinkingBudget`, Strata's own levels): a few
    /// thousand tokens per step suffice to choose the next tool call.
    pub fn thinking_budget(&self, context_window: u32) -> Option<u32> {
        if let Some(budget) = self.thinking_budget {
            return (budget > 0).then_some(budget);
        }
        // Never more than an eighth of the window per step, whatever the level.
        let ceiling = (context_window / 8).max(1024);
        let budget = match self.reasoning_effort.as_deref() {
            Some("none") => return None,
            Some("low") => 2048,
            Some("high") => 16_384,
            Some("medium") => 8192,
            // No level chosen: a sixteenth of the window, between 2,048 and 8,192.
            _ => (context_window / 16).clamp(2048, 8192),
        };
        Some(budget.min(ceiling))
    }
}

/// Number of retries granted when criteria still fail. Beyond that, control is handed back: a
/// model that cannot manage in three passes will not manage in ten, and the user must know
/// rather than wait.
const MAX_VERIFICATION_ROUNDS: usize = 2;

/// Tools that only read: several of them in one reply run together (see `Agent::run_tools`).
fn reads_only(name: &str) -> bool {
    matches!(name, "read" | "grep" | "glob" | "list" | "web_search" | "web_fetch")
}

/// A shell command that rewrites a file in place (`sed -i`, `perl -pi`): blind, a wrong pattern
/// breaks lines nobody sees - twice in one session of 2026-11-29 ("Ma sed a abîmé une ligne non
/// touchée"). `edit` checks the text it replaces.
fn rewrites_in_place(command: &str) -> bool {
    command.split(['\n', ';', '|', '&']).any(|segment| {
        // The program is the first word that is not an assignment (`LANG=C sed -i ...`).
        let mut words = segment.split_whitespace().skip_while(|w| w.contains('=') && !w.starts_with('-'));
        let Some(program) = words.next() else { return false };
        // Every option, wherever it stands (`sed -e 's/a/b/' -i f`).
        let flags: Vec<&str> = words.filter(|f| f.starts_with('-')).collect();
        match program.rsplit(['/', '\\']).next().unwrap_or(program) {
            "sed" => flags.iter().any(|f| *f == "--in-place" || f.starts_with("--in-place=") || (!f.starts_with("--") && f.contains('i'))),
            "perl" => flags.iter().any(|f| !f.starts_with("--") && f.contains('i')),
            _ => false,
        }
    })
}

/// Sent instead of running a command that rewrites a file in place.
const IN_PLACE_REFUSED: &str = "refused: this command rewrites a file in place (`sed -i`, `perl -pi`), blind - a wrong \
pattern breaks lines unseen. Use `edit` (it checks the exact text it replaces; `all: true` for every occurrence), or \
`write` for a whole new content.";

/// A call still running this long after the user wrote goes on in the background (see
/// `Agent::user_waiting`); a shorter one is waited for, as before.
const DETACH_AFTER: std::time::Duration = std::time::Duration::from_millis(1500);

/// Tools whose call may take long and leaves nothing half done when it goes on alone: a command,
/// a page read. An edit or a write is quick, and a file opened for it must close after it.
fn detachable(name: &str) -> bool {
    matches!(name, "bash" | "web_fetch" | "web_search" | "wait")
}

/// Stands for a call that went on in the background, in the step's results.
fn detached_result(seconds: u64) -> String {
    format!(
        "Still running, in the background (for {seconds} s so far): the user sent you a message meanwhile, \
         right below. Answer it now. This call's result will be given to you as soon as it ends - do not run it again."
    )
}

/// A call that went on in the background when the user wrote during it.
struct DetachedCall {
    id: String,
    summary: String,
    started: std::time::Instant,
    handle: tokio::task::JoinHandle<ToolOutcome>,
}

/// Holds back, in the text streamed to the screen, the markup of a tool call written as text
/// (`<tool_call>`, `<function=…>`): the server or the recovery reads it as a call, or drops it -
/// either way it is not words for the user, who saw it scroll by (2026-11-29).
#[derive(Default)]
struct CallMarkupFilter {
    held: String,
    /// Inside a call's markup, until this closing tag.
    closing: Option<&'static str>,
}

impl CallMarkupFilter {
    const OPENINGS: [(&'static str, &'static str); 2] = [("<tool_call>", "</tool_call>"), ("<function=", "</function>")];

    /// The part of `text` to show now.
    fn push(&mut self, text: &str) -> String {
        self.held.push_str(text);
        let mut shown = String::new();
        loop {
            match self.closing {
                Some(close) => match self.held.find(close) {
                    Some(at) => {
                        self.held.drain(..at + close.len());
                        self.closing = None;
                    }
                    None => {
                        // Keep only what may be the start of the closing tag.
                        let keep = self.held.len().saturating_sub(close.len());
                        let cut = (keep..=self.held.len()).find(|i| self.held.is_char_boundary(*i)).unwrap_or(self.held.len());
                        self.held.drain(..cut);
                        return shown;
                    }
                },
                None => {
                    let found = Self::OPENINGS.iter().filter_map(|(open, close)| self.held.find(open).map(|at| (at, *open, *close))).min_by_key(|(at, ..)| *at);
                    match found {
                        Some((at, open, close)) => {
                            shown.push_str(self.held[..at].trim_end_matches('\n'));
                            self.held.drain(..at + open.len());
                            self.closing = Some(close);
                        }
                        None => {
                            // Hold a tail that may be the start of an opening tag.
                            let hold = Self::OPENINGS
                                .iter()
                                .flat_map(|(open, _)| (1..open.len()).rev().filter(|n| self.held.ends_with(&open[..*n])).take(1))
                                .max()
                                .unwrap_or(0);
                            // The line breaks before a tag that may open go with it.
                            let hold = if hold > 0 {
                                let before = &self.held[..self.held.len() - hold];
                                hold + (before.len() - before.trim_end_matches('\n').len())
                            } else {
                                hold
                            };
                            let cut = self.held.len() - hold;
                            shown.push_str(&self.held[..cut]);
                            self.held.drain(..cut);
                            return shown;
                        }
                    }
                }
            }
        }
    }
}

/// Aborts a spawned call when the turn stops while waiting for it (Escape): dropping the call's
/// future is what kills its process tree, as when it ran in place.
struct AbortOnDrop(Option<tokio::task::JoinHandle<ToolOutcome>>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

/// Resumes granted when a response is cut off by the output limit. A local model that reasons at
/// length can hit it before having written its answer; handing back that cut text as if it were
/// complete would be worse than saying so.
const MAX_CONTINUATIONS: usize = 2;

/// The tool that ends a turn (outside plan mode). A turn no longer ends because a reply calls no
/// tool: reading that as "finished" ended turns on "Je le corrige tout de suite." with nothing
/// done, and no reading of the words can catch every way of saying it (2026-11-07 to 11-29). The
/// model now ends its turn on purpose, or is made to call a tool (`tool_choice: required`).
const DONE: &str = "done";

fn done_tool_spec() -> ToolSpec {
    ToolSpec::new(
        DONE,
        "Ends your turn and hands control back to the user. Call it only when the task is finished, when you          need the user (a question you wrote, a decision, something only they can do), or when you cannot go          further. Write your final message to the user as text in the same reply, or pass it as `answer` - never          both, and leave `answer` out when you already wrote that message. Call it alone, not with other tools.          A reply without any tool call does not end your turn.",
        json!({
            "type": "object",
            "properties": {
                "answer": {"type": "string", "description": "Your final message to the user, if not already written as text in this reply"}
            }
        }),
    )
}

/// Sent after a reply with no tool call, outside plan mode: the next request requires a call.
const END_NOTE: &str = "[Harness: your reply has no tool call, and a turn ends only through the `done` tool. If the task is finished, or you are waiting for the user, call `done` now, without repeating what you wrote. Otherwise make the next tool call now.]";

/// The note sent after a reply without a call, naming the tools: forced to call without the
/// list in view, the model wrote names of its own (`run`, `exec` for `bash`), which the server
/// drops, and the turn went round on empty calls (2026-11-29, 45k tokens in). After a forced
/// reply that still held no valid call, it says why.
fn end_note(tools: &[ToolSpec], after_failed_call: bool) -> String {
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    let mut note = String::from(END_NOTE.trim_end_matches(']'));
    if after_failed_call {
        note.push_str(" Your last reply held no valid tool call: a call to a name that is not one of your tools is dropped.");
    }
    note.push_str(&format!(" Your tools, by their exact names: {}.]", names.join(", ")));
    note
}

/// The note asking for a call after a reply without one ([`end_note`]).
fn is_end_note(message: &Message) -> bool {
    message.role == po_core::Role::User
        && message.content.len() == 1
        && matches!(&message.content[0], ContentBlock::Text { text } if text.starts_with(END_NOTE.trim_end_matches(']')))
}

/// A reply's text that is only the markup of a call the server could not read (`<tool_call>
/// </tool_call>`): not words for the user.
fn is_call_debris(text: &str) -> bool {
    let rest = text.replace("<tool_call>", "").replace("</tool_call>", "");
    text.contains("<tool_call>") && rest.trim().is_empty()
}

/// Replies in a row without any call (the forced ones included) before the turn is stopped: a
/// server that ignores `tool_choice` must not keep the turn going for ever. Not 1: a forced reply
/// can still come back empty - Strata drops a call to an undeclared name (`Read` for `read`, seen
/// once in 18 forced replies on 2026-11-29), and the next forced request goes through.
const MAX_BARE_REPLIES: usize = 4;

/// Answer to a `done` sent with nothing said to the user since the last tools ran.
const DONE_NEEDS_WORDS: &str = "Turn not ended: the user has not read anything from you since your last tools ran. Write your final message to them (as text, or in `answer`), with this `done` call.";

/// Answer to a `done` sent with other calls: they ran, and the model has not seen their results.
const DONE_NOT_ALONE: &str = "Turn not ended: other calls ran in the same reply. Read their results, then call `done` alone once the task is finished.";

/// Sent with a refusal: the model must not reach what was refused by another way.
const OUTSIDE_BOUNDARY: &str = "This is a boundary, not an obstacle: do not reach the same file another way (a shell \
command, a copy, a hash). Continue without it, or ask the user.";

/// Sent when the harness bans a call outright (no approval can lift it). Says what the model can
/// do, rather than leaving it to retry the same call.
const SECURITY_REFUSED: &str = "call refused by the harness security policy (a destructive or system-level command): do not retry it as is. Reach the goal another way, or tell the user what you need.";

/// Sent when the user refuses a call.
const USER_REFUSED: &str = "the user refused this call: do not do the same thing another way. Propose a different \
approach, or ask the user what they want.";

/// The path a path tool was refused, read from its error ("absolute path refused: X",
/// "path X escapes the workspace").
fn refused_path(error: &str) -> Option<&str> {
    if let Some((_, rest)) = error.split_once("absolute path refused: ") {
        return rest.lines().next().map(str::trim).filter(|p| !p.is_empty());
    }
    let end = error.find(" escapes the workspace")?;
    let start = error[..end].rfind("path ")? + "path ".len();
    Some(error[start..end].trim()).filter(|p| !p.is_empty())
}

/// Sent when a write targets a network share: resolving such a path makes Windows contact the
/// server (and send credentials), so it is refused before anything is looked at.
const NETWORK_PATH_REFUSED: &str = "network paths (\\\\server\\share, //server/share) are refused: write to a local \
path. If the file must go on a share, tell the user to copy it there.";

/// A UNC path (`\\server\share\x`, `\\?\UNC\server\...`, `//server/share/x`).
fn is_network_path(raw: &str) -> bool {
    // `\\?\C:\dir` is a local path in its verbatim spelling: it becomes `C:\dir` (text only, the
    // disk is not consulted), and `\\?\UNC\server\x` becomes `\\server\x`.
    let raw = po_tools::workspace::simplified(std::path::PathBuf::from(raw.trim().trim_matches(['"', '\'', '`']))).to_string_lossy().into_owned();
    let mut chars = raw.chars();
    matches!((chars.next(), chars.next()), (Some('\\' | '/'), Some('\\' | '/')))
}

/// Where a `write`/`edit` call would land when its path leaves the workspace: the folder to open
/// and the file in it, absolute (an opened folder is reached by absolute path only). `None` for
/// a path inside, or one that does not read.
fn outside_target(workspace: &po_tools::workspace::Workspace, input: &Value) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    use po_tools::workspace::PathError;
    let raw = input.get("path").and_then(Value::as_str)?.trim();
    // Never canonicalized: that would reach for the network share before the user is asked.
    if is_network_path(raw) {
        return None;
    }
    if !matches!(workspace.resolve(raw), Err(PathError::Escapes(_) | PathError::Absolute(_))) {
        return None;
    }
    let given = std::path::PathBuf::from(raw);
    let joined = if given.is_absolute() { given } else { workspace.root().join(given) };
    // `..` taken away by hand: the file may not exist yet.
    let mut target = std::path::PathBuf::new();
    for part in joined.components() {
        match part {
            std::path::Component::ParentDir => {
                target.pop();
            }
            std::path::Component::CurDir => {}
            other => target.push(other),
        }
    }
    let name = target.file_name()?.to_owned();
    let dir = po_tools::workspace::canonical(target.parent()?.to_path_buf());
    let file = dir.join(name);
    Some((dir, file))
}

/// Last component of a path written with either separator, lowercased (Windows does not tell
/// case apart).
fn file_name_of(path: &str) -> Option<String> {
    path.trim_matches(['"', '\'', '`'])
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty() && *part != "." && *part != "..")
        .map(str::to_lowercase)
}

/// A path of a shell command that leaves the workspace and names a file a path tool was refused:
/// the same file reached another way (`cat` on a copy, `../..`). Paths inside the workspace, and
/// other files, stay free.
fn reaches_refused_file(command: &str, refused: &[String], root: &std::path::Path) -> Option<String> {
    if refused.is_empty() {
        return None;
    }
    let root = comparable_path(&root.display().to_string());
    command
        .split(|c: char| c.is_whitespace() || "\"'`;|&<>()=,".contains(c))
        .filter(|token| !token.is_empty())
        .find(|token| {
            let absolute = token.starts_with(['/', '\\', '~'])
                || (token.len() > 2 && token.as_bytes()[1] == b':' && token.as_bytes()[0].is_ascii_alphabetic());
            let outside = token.contains("..") || (absolute && !comparable_path(token).starts_with(&root));
            outside && file_name_of(token).is_some_and(|name| refused.contains(&name))
        })
        .map(str::to_owned)
}

/// A path in one form whichever shell wrote it: forward slashes, lowercase, `/d/x` as `d:/x`
/// (Git Bash), without a `\\?\` prefix.
fn comparable_path(path: &str) -> String {
    let path = path.trim_start_matches(r"\\?\").replace('\\', "/").to_lowercase();
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && (bytes.len() == 2 || bytes[2] == b'/') {
        return format!("{}:{}", &path[1..2], &path[2..]);
    }
    path
}

/// Is `done` the only call of the reply?
fn calls_done_alone(message: &Message) -> bool {
    let mut calls = message.tool_uses();
    matches!(calls.next(), Some((_, name, _)) if name == DONE) && calls.next().is_none()
}

/// The reply without its `done` call, and the `answer` the call carried.
fn without_done(message: &Message) -> (Message, Option<String>) {
    let mut answer = None;
    let content = message
        .content
        .iter()
        .filter(|block| match block {
            ContentBlock::ToolUse { name, input, .. } if name == DONE => {
                answer = input.get("answer").and_then(Value::as_str).map(str::trim).filter(|a| !a.is_empty()).map(str::to_owned);
                false
            }
            _ => true,
        })
        .cloned()
        .collect::<Vec<_>>();
    let mut stripped = Message { role: message.role, content };
    if let Some(answer) = &answer {
        stripped.content.push(ContentBlock::text(answer));
    }
    (stripped, answer)
}

const CONTINUE_PROMPT: &str = "[Your previous reply was cut off by the length limit. \
     Resume exactly where it stops, without repeating what is already written.]";
/// What an answer needs at minimum: less than that and a model cannot even write one tool call.
const MIN_ANSWER_TOKENS: u32 = 1024;
/// A reasoning budget never shrinks below this: a server left without one derives it from
/// `max_tokens` on its own, and takes most of it (observed on Strata: three quarters).
const MIN_THINKING_TOKENS: u32 = 256;

/// Verification instruction. The response format is imposed so failures can be counted without
/// asking the model for JSON, which a small local model readily breaks.
fn verification_prompt(criteria: &[String]) -> String {
    let mut text = String::from(
        "[Automatic verification] Now verify each of the acceptance criteria below, using the tools \
         to check (read, run, test) rather than assuming. First fix anything that does not pass. \
         End your reply with one line per criterion, exactly in the form `OK: <criterion>` or \
         `FAIL: <criterion> - <reason>`.\n",
    );
    for (i, c) in criteria.iter().enumerate() {
        text.push_str(&format!("{}. {c}\n", i + 1));
    }
    text
}

/// Counts the verdicts of a report: (passed, failed). Lines that do not follow the format are
/// ignored; a report without any verdict counts as inconclusive. The old French `ÉCHEC` is still
/// accepted.
pub fn count_verdicts(text: &str) -> (usize, Vec<String>) {
    let mut ok = 0;
    let mut failed = Vec::new();
    for line in text.lines() {
        let line = line.trim().trim_start_matches(['-', '*', '•', ' ']).trim_start_matches('`');
        let upper = line.to_uppercase();
        if upper.starts_with("OK:") || upper.starts_with("OK :") {
            ok += 1;
        } else if upper.starts_with("ÉCHEC") || upper.starts_with("ECHEC") || upper.starts_with("FAIL") {
            failed.push(line.split_once(':').map(|(_, r)| r.trim().trim_end_matches('`').to_owned()).unwrap_or_default());
        }
    }
    (ok, failed)
}

pub struct Agent {
    providers: HashMap<String, Arc<dyn Provider>>,
    router: Router,
    registry: Registry,
    ctx: ToolContext,
    approver: Arc<dyn Approver>,
    pub session: Session,
    /// Allow the agent to delegate. A subagent does not delegate itself: otherwise a chain of
    /// delegation could fold back on itself indefinitely.
    delegation_enabled: bool,
    pub settings: SessionSettings,
    /// Timing of the last call, for `/cache`.
    last_call: Option<CallStats>,
    /// Context added by the user outside the conversation (output of a `!command`), attached
    /// to their next request.
    pending_context: Vec<String>,
    /// Folders where file changes need no approval (Po's own source under Po Labs).
    approved_dirs: Vec<std::path::PathBuf>,
    /// Parking of the server cache, with the server it applies to.
    parking: Option<(String, Arc<dyn Parking>)>,
    /// Identifier of the conversation for the parking (the saved session's id).
    pub session_key: Option<String>,
    /// Model calls allowed in one turn before handing back: enough for a conversation, more for
    /// an autonomous session (Po Labs explores, changes, then builds).
    pub max_steps: usize,
    /// Reminds the model to tell the user where things stand during a long turn (the session's
    /// agent; not a subagent, whose words go to its card).
    pub progress_updates: bool,
    /// The next request must call a tool (see `DONE`): set after a reply without any call.
    force_call: bool,
    /// What the model committed to for the current task (auto mode), checked by Po.
    pub goals: Option<goals::Goals>,
    /// Subagents paused with the turn, resumed first when it resumes.
    paused_subagents: Vec<PausedSubagent>,
    /// The card of each subagent call (see `SubagentJob::card`): a run taken up again after it
    /// failed, even several times, goes on in the first one's.
    subagent_cards: HashMap<String, String>,
    /// Model orchestrating the current turn: by default, the subagents' one.
    orchestrator: Option<ModelSpec>,
    /// Available subagents (built-in, permanent, project roles).
    profiles: Vec<Profile>,
    pub subagent_settings: SubagentSettings,
    /// Simultaneous sessions announced by each server (its slots), by server key.
    server_slots: HashMap<String, usize>,
    /// Slots shared with another session working at the same time, if any.
    ledger: Option<Arc<SlotLedger>>,
    /// The slot this agent's turn holds while it generates.
    turn_slot: Option<SlotGuard>,
    /// Subagents launched without being waited for.
    background: Vec<BackgroundJob>,
    next_background: usize,
    /// Environment (workspace, system, shell) also given to the subagents: without it, they
    /// do not know where their commands start from.
    subagent_preamble: String,
    /// Only one approval request on screen at a time, whichever agent raises it.
    approvals: Arc<tokio::sync::Mutex<()>>,
    /// Who puts the model's questions to the user. Without it, the `question` tool is not
    /// offered.
    asker: Option<Arc<dyn question::Asker>>,
    /// Plan, builder or bypass: shared with the interface, reread on every tool call.
    work_mode: WorkModeHandle,
    /// Last mode the model was informed of.
    announced_mode: WorkMode,
    /// A plan the user just launched: its implementation starts, in a fresh context, at the next
    /// safe point of the turn.
    plan_start: Option<PlanStart>,
    /// The plan this turn implements (launched from plan mode): the reviewer reads it too.
    launched_plan: Option<String>,
    /// Last rigor the model was informed of.
    announced_rigor: Option<review::Rigor>,
    /// A rigor forced by the host (tests, benches); `None`: the user's preference.
    rigor_override: Option<review::Rigor>,
    /// The working tree when the turn started: its changes are reviewed against it.
    turn_snapshot: Option<review::Snapshot>,
    /// Where to send the subagents' activity (the interface shows it separately).
    monitor: Option<SubagentMonitor>,
    /// Session title, written by the model after the first exchange.
    pub title: Option<String>,
    /// Pause requested by the interface (settings changed during the turn), and the paused turn.
    pause: Arc<AtomicBool>,
    /// The user wrote during the turn and the message waits for the next safe point: a long call
    /// in progress goes on in the background so the model can answer (see `DETACH_AFTER`).
    user_waiting: Arc<AtomicBool>,
    /// Calls that went on in the background; their results join the next step's.
    detached: Vec<DetachedCall>,
    paused: Option<TurnState>,
    /// The running subagents' conversations, step by step.
    progress: SubagentProgress,
    /// Saves the session as it stands, at each safe point of a turn: a crash then loses at most
    /// the step in progress.
    checkpoint: Option<Checkpoint>,
    pub context_warning_emitted: bool,
    /// Names of the files a path tool was refused (outside the workspace): a shell command
    /// reaching one of them by another path is refused too.
    refused_files: Vec<String>,
    /// The folder outside the workspace open for the write call in progress: closed again after
    /// the call, or at the start of the next turn if the call was stopped halfway.
    outside_open: Option<std::path::PathBuf>,
    /// What the host perceives that the agent cannot (see [`awareness`]). Without it, the model
    /// is told nothing about the harness.
    senses: Option<Arc<dyn awareness::Senses>>,
    /// The pack the session works with (see [`pack`]): each role's model in place of one model.
    pack: Option<pack::Pack>,
    /// Starts the pack's models: the host knows the engines.
    switcher: Option<Arc<dyn pack::Switcher>>,
    /// The pack's model made ready last (its name, the router's), and when: asked again only after
    /// a while, or once another was.
    pack_ready: Option<(String, String, std::time::Instant)>,
    /// A pack's model that could not start, and when: not tried again for a while.
    pack_failed: Option<(String, std::time::Instant)>,
    /// The model a pack gives the subagent being prepared.
    pack_subagent: Option<String>,
    /// In auto mode, the model each turn role was given for the turn going on: it does not change
    /// hands in the middle of a turn as the figures move.
    auto_turn: HashMap<pack::Role, String>,
    /// In auto mode, the subagents' tasks given per role so far: one in [`pack::EXPLORE_EVERY`]
    /// tries a model little seen.
    auto_tasks: HashMap<pack::Role, u32>,
    /// In auto mode, the model last said for each role: a choice is said when it changes.
    auto_said: HashMap<pack::Role, String>,
    /// Where the copies of the workspace a replay works in go (`replay`); `None`: no replay.
    replay_root: Option<std::path::PathBuf>,
    /// Whether the model is told about the harness (the user's `awareness` preference, read by
    /// the host).
    pub awareness: bool,
    /// The lines of the state as the model last read them: only the difference is said again.
    announced_state: Vec<String>,
    /// Turns begun in this session, to date the failures and the set-aside questions.
    turn_no: u32,
    failures: Vec<awareness::Failure>,
    /// Questions the user did not answer (set aside or closed), reminded for a while.
    deferred: Vec<awareness::Deferred>,
    /// When the user's last message arrived.
    last_turn_end: Option<std::time::Instant>,
    /// The state block of the turn about to begin, put after the mentions are read.
    pending_state: Option<String>,
    /// The last reply was cut by the output limit (a call cut that way is not also invalid).
    last_reply_cut: bool,
    /// Where the host wants the snags of the session written down.
    friction_recorder: Option<awareness::FrictionRecorder>,
    /// When this conversation was last saved to disk (see `park_in_background` and the saves
    /// between the steps of a long turn).
    last_parked: Arc<std::sync::Mutex<Option<std::time::Instant>>>,
    /// Held while something else than the conversation uses the server's slot (a title, a Po Labs
    /// question, a save): the conversation's next request waits until its cache is back.
    aside: Arc<tokio::sync::Mutex<()>>,
}

/// A request beside the conversation, on the slot that holds it: the conversation's cache is
/// saved before and loaded back after (see [`Agent::beside`]).
struct Beside {
    parking: Option<(Arc<dyn Parking>, String)>,
    _turn: tokio::sync::OwnedMutexGuard<()>,
}

impl Beside {
    async fn run<T>(self, request: impl std::future::Future<Output = T>) -> T {
        let parked = match &self.parking {
            Some((parking, key)) => parking.park(key).await,
            None => false,
        };
        let answer = request.await;
        if let Some((parking, key)) = self.parking.filter(|_| parked) {
            parking.unpark(&key).await;
        }
        answer
    }
}

/// What `/state` reports about Po's perception of the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateView {
    /// The lines the model last read.
    pub announced: Vec<String>,
    /// The lines as they stand now.
    pub current: Vec<String>,
    /// The block the model will be handed at its next turn, if anything changed.
    pub next: Option<String>,
    /// The `awareness` setting: off, the model is told nothing.
    pub enabled: bool,
}

/// Where a turn stands: what is needed to resume it after a pause.
#[derive(Debug, Clone, Copy)]
struct TurnState {
    start: usize,
    usage: Usage,
    cost_before: f64,
    verification_round: usize,
    continuations: usize,
    /// How many times this turn already went past its round-trip bound.
    loops: usize,
}

impl Agent {
    pub fn new(
        router: Router,
        registry: Registry,
        ctx: ToolContext,
        system: impl Into<String>,
        approver: Arc<dyn Approver>,
    ) -> Self {
        Self {
            providers: HashMap::new(),
            router,
            registry,
            ctx,
            approver,
            session: Session::new(system),
            delegation_enabled: true,
            settings: SessionSettings::default(),
            last_call: None,
            pending_context: Vec::new(),
            approved_dirs: Vec::new(),
            parking: None,
            session_key: None,
            max_steps: TURN_STEPS,
            progress_updates: true,
            force_call: false,
            goals: None,
            paused_subagents: Vec::new(),
            subagent_cards: HashMap::new(),
            progress: SubagentProgress::default(),
            checkpoint: None,
            context_warning_emitted: false,
            refused_files: Vec::new(),
            outside_open: None,
            senses: None,
            pack: None,
            switcher: None,
            pack_ready: None,
            pack_failed: None,
            pack_subagent: None,
            auto_turn: HashMap::new(),
            auto_tasks: HashMap::new(),
            auto_said: HashMap::new(),
            replay_root: None,
            awareness: true,
            announced_state: Vec::new(),
            turn_no: 0,
            failures: Vec::new(),
            deferred: Vec::new(),
            last_turn_end: None,
            pending_state: None,
            last_reply_cut: false,
            friction_recorder: None,
            last_parked: Arc::new(std::sync::Mutex::new(None)),
            aside: Arc::default(),
            orchestrator: None,
            profiles: subagents::builtins(),
            subagent_settings: SubagentSettings::default(),
            server_slots: HashMap::new(),
            ledger: None,
            turn_slot: None,
            background: Vec::new(),
            next_background: 1,
            subagent_preamble: String::new(),
            approvals: Arc::new(tokio::sync::Mutex::new(())),
            asker: None,
            work_mode: WorkModeHandle::default(),
            announced_mode: WorkMode::Build,
            plan_start: None,
            launched_plan: None,
            announced_rigor: None,
            rigor_override: None,
            turn_snapshot: None,
            monitor: None,
            title: None,
            pause: Arc::new(AtomicBool::new(false)),
            user_waiting: Arc::new(AtomicBool::new(false)),
            detached: Vec::new(),
            paused: None,
        }
    }

    /// Request that has the model write a session title, ready to go without borrowing the
    /// agent: the interface launches it in the background after the first exchange.
    ///
    /// It reuses the system prompt, tools and history identically, then adds the request, so it
    /// starts from the conversation's cache. Not every engine can go back to where the
    /// conversation was afterwards (Strata's Qwen4 cannot: the next message read 97k tokens
    /// again), so a long one is saved before and loaded back after.
    pub fn title_job(&self) -> Option<impl std::future::Future<Output = Option<String>> + Send + 'static> {
        let model = self.session_model()?;
        let provider = self.providers.get(&model.id).cloned()?;
        let mut messages = self.session.messages.clone();
        messages.push(Message::user(
            "[Harness request, outside the conversation] Give this work session a title: 3 to 6 words, \
             in the language of the conversation, no quotation marks or final punctuation. Reply with the \
             title only, without any tool.",
        ));
        let request = apply_settings(
            &self.settings,
            Completion::new(model.clone(), self.session.system.clone(), messages).with_tools(self.main_tools(&model)),
        );
        let beside = self.beside(&model)?;
        Some(async move {
            let response = beside.run(provider.complete(&request)).await.ok()?;
            clean_title(&response.message.visible_text())
        })
    }

    /// A single call to the session's model outside the conversation, to run in a task of its
    /// own (the interface goes on meanwhile): `system` and `prompt` alone, no tools.
    pub fn once_job(
        &self,
        system: &str,
        prompt: &str,
    ) -> Option<impl std::future::Future<Output = Result<String, String>> + Send + 'static> {
        let model = self.session_model()?;
        let provider = self.providers.get(&model.id).cloned()?;
        let beside = self.beside(&model)?;
        let request = apply_settings(&self.settings, Completion::new(model, system.to_owned(), vec![Message::user(prompt)]));
        Some(async move {
            beside.run(provider.complete(&request)).await.map(|r| r.message.visible_text()).map_err(|e| e.to_string())
        })
    }

    /// Like [`Self::once_job`], for a mechanical answer (a classification, an extraction): on a
    /// local model, thinking is switched off. Measured on Strata (Qwen3.8, 2026-11-07): routing
    /// and extraction were as exact without thinking (32/32, 24/24) and 2 to 3 times faster. Only
    /// for a call that does not share the conversation: the level changes the system prompt, so
    /// a request on the conversation's prefix would have it reread.
    fn quick_job(
        &self,
        system: &str,
        prompt: &str,
    ) -> Option<impl std::future::Future<Output = Result<String, String>> + Send + 'static> {
        let model = self.session_model()?;
        let provider = self.providers.get(&model.id).cloned()?;
        let request = quick_request(apply_settings(
            &self.settings,
            Completion::new(model, system.to_owned(), vec![Message::user(prompt)]),
        ));
        Some(async move {
            provider.complete(&request).await.map(|r| r.message.visible_text()).map_err(|e| e.to_string())
        })
    }

    /// Dynamically verifies whether an unknown or ambiguous shell command is safe and read-only
    /// for execution in Plan Mode, querying the model outside the main conversation.
    pub async fn verify_plan_read_command(&self, command: &str) -> bool {
        let Some(job) = self.quick_job(
            "You are a strict security gate for an AI assistant operating in read-only Plan Mode.              Your role is to decide if a shell command is strictly read-only and safe to execute in Plan Mode.",
            &format!(
                "Command: {command}\n\n                 Does this command modify files on disk, change repository state, delete/create resources,                  or alter system state?\n                 If it is strictly a read, query, status, check, or inspection operation, respond with the single word READ.\n                 If it modifies, writes, installs, deletes, or mutates state, respond with the single word WRITE."
            ),
        ) else {
            return false;
        };

        match tokio::time::timeout(std::time::Duration::from_secs(5), job).await {
            Ok(Ok(response)) => {
                let trimmed = response.trim().to_uppercase();
                trimmed.starts_with("READ")
            }
            _ => false,
        }
    }

    /// Plugs in the display of the subagents' activity.
    pub fn set_subagent_monitor(&mut self, monitor: SubagentMonitor) {
        self.monitor = Some(monitor);
    }

    /// Shared work mode: the interface changes it, the agent rereads it on every tool.
    pub fn work_mode(&self) -> WorkModeHandle {
        self.work_mode.clone()
    }

    /// Plugs in the interface that puts the model's questions to the user.
    pub fn set_asker(&mut self, asker: Arc<dyn question::Asker>) {
        self.asker = Some(asker);
    }

    /// Who answers questions (the terminal, the phone): none when nobody can (`po -p`).
    pub fn asker(&self) -> Option<Arc<dyn question::Asker>> {
        self.asker.clone()
    }

    pub fn profiles(&self) -> &[Profile] {
        &self.profiles
    }

    /// Replaces the subagent profiles (at startup, or after creating one).
    pub fn set_profiles(&mut self, profiles: Vec<Profile>) {
        self.profiles = profiles;
    }

    pub fn set_subagent_preamble(&mut self, text: impl Into<String>) {
        self.subagent_preamble = text.into();
    }

    /// Records the number of simultaneous sessions of a local server (`/props`).
    /// The servers whose slots are known, and how many each has.
    pub fn server_slot_counts(&self) -> impl Iterator<Item = (&str, usize)> {
        self.server_slots.iter().map(|(endpoint, count)| (endpoint.as_str(), *count))
    }

    pub fn set_server_slots(&mut self, endpoint: impl Into<String>, slots: usize) {
        self.server_slots.insert(endpoint.into(), slots.max(1));
    }

    /// Slots announced by a model's server. Unknown: one for a local server (the common case,
    /// and the only safe one), four for a remote service.
    pub fn detected_slots(&self, model: &ModelSpec) -> usize {
        let key = endpoint_key(model);
        self.server_slots.get(&key).copied().unwrap_or(if model.is_local() { 1 } else { 4 })
    }

    /// Model serving the session: the last turn's, otherwise the one the router would pick.
    pub fn session_model(&self) -> Option<ModelSpec> {
        // Chosen since the last turn: that one answers the next, not the one that answered last.
        if let Some(pinned) = self.router.pinned().filter(|id| !self.router.is_disabled(id)).and_then(|id| self.router.get(id)) {
            return Some(pinned.clone());
        }
        self.orchestrator.clone().or_else(|| self.pick(TaskClass::Orchestration).ok().map(|(m, _)| m))
    }

    /// Simultaneous sessions allowed on a server, main agent included: the user's setting for
    /// the session's server, otherwise what the server announces.
    /// Slots the server at `endpoint` announced (1 when unknown).
    fn parallel_limit_at(&self, endpoint: &str) -> usize {
        self.server_slots.get(endpoint).copied().unwrap_or(1)
    }

    /// Shares the servers' slots with another session working at the same time.
    pub fn share_slots(&mut self, ledger: Arc<SlotLedger>) {
        self.ledger = Some(ledger);
    }

    /// Slots of the session's server, for the sessions working side by side.
    pub fn session_slots(&self) -> usize {
        self.session_model().map(|m| self.parallel_limit(&m)).unwrap_or(1)
    }

    /// Gives back the slot of a turn that ended without finishing (interrupted).
    pub fn end_turn_slot(&mut self) {
        self.turn_slot = None;
    }

    /// The session's slot, taken for the turn (only when slots are shared).
    fn hold_turn_slot(&mut self) {
        if let (Some(ledger), Some(model)) = (self.ledger.clone(), self.session_model()) {
            self.turn_slot = Some(ledger.take(&endpoint_key(&model)));
        }
    }

    /// Slots held on a server: by the sessions sharing it, or else by this agent's background tasks.
    fn held_on(&self, endpoint: &str) -> usize {
        match &self.ledger {
            Some(ledger) => ledger.used(endpoint),
            None => self.background_on(endpoint),
        }
    }

    /// The user's setting lowers the server's count, never raises it: requests beyond the slots a
    /// server announced only queue there, each evicting the other's cache from the slot.
    pub fn parallel_limit(&self, model: &ModelSpec) -> usize {
        let key = endpoint_key(model);
        let on_session_server = self.session_model().is_some_and(|s| endpoint_key(&s) == key);
        match self.subagent_settings.max_parallel {
            Some(n) if on_session_server => match self.server_slots.get(&key) {
                Some(&announced) => n.clamp(1, announced),
                None => n.max(1),
            },
            _ => self.detected_slots(model),
        }
    }

    /// Asks a local model's server how many requests it serves at once, when Po does not know
    /// yet (it was not answering when the session started: Po was starting it, or the user did
    /// later) or `again` (a server may be restarted with another count).
    async fn learn_slots(&mut self, model: &ModelSpec, again: bool) {
        let key = endpoint_key(model);
        if !model.is_local() || (!again && self.server_slots.contains_key(&key)) {
            return;
        }
        if let Some(provider) = self.providers.get(&model.id).cloned()
            && let Some(slots) = provider.slots().await
        {
            self.set_server_slots(key, slots);
        }
    }

    /// Background subagents not yet collected.
    pub fn background_count(&self) -> usize {
        self.background.len()
    }

    /// Model picked for a profile, with how it was chosen.
    pub fn model_choice(&self, profile: &Profile) -> String {
        self.subagent_settings
            .models
            .get(&profile.name)
            .cloned()
            .or_else(|| profile.model.clone())
            .unwrap_or_else(|| "session".to_owned())
    }

    /// Single call to the session's model, outside the conversation: the history is neither
    /// read nor modified. Used to write a subagent from a description.
    pub async fn complete_once(&mut self, system: &str, prompt: &str) -> Result<String, AgentError> {
        let model = self.session_model().ok_or_else(|| AgentError::NoModel("orchestration".into()))?;
        let provider = self.providers.get(&model.id).cloned().ok_or_else(|| AgentError::NoProvider(model.id.clone()))?;
        let request = if model.origin.is_local() {
            self.side_request(&model, &format!("{system}\n\n{prompt}"), self.session.messages.len())
        } else {
            apply_settings(&self.settings, Completion::new(model.clone(), system.to_owned(), vec![Message::user(prompt)]))
        };
        let started = std::time::Instant::now();
        let response = provider.complete(&request).await?;
        self.session.record(&model.id, response.usage, &model.pricing, started.elapsed().as_secs_f64());
        Ok(response.message.visible_text())
    }

    /// Runs a command typed by the user themselves (`!command`). No approval request: they
    /// wrote it. The output will be attached to their next request.
    pub async fn run_user_command(&mut self, command: &str) -> ToolOutcome {
        let outcome = match self.registry.get("bash") {
            Some(tool) => tool.run("user", json!({"command": command}), &self.ctx).await,
            None => ToolOutcome::error("user", "bash tool unavailable"),
        };
        self.pending_context.push(format!(
            "Output of the command `{command}` run by the user{}:\n```\n{}\n```",
            if outcome.is_error { " (failed)" } else { "" },
            outcome.content.trim_end()
        ));
        outcome
    }

    /// The folder this agent works in.
    pub fn workspace_root(&self) -> &std::path::Path {
        self.ctx.workspace.root()
    }

    /// Changes the workspace root this agent works in.
    pub fn set_workspace(&mut self, root: impl Into<std::path::PathBuf>) {
        let reads_everywhere = self.ctx.workspace.reads_everywhere();
        self.ctx.workspace = po_tools::Workspace::new(root);
        if reads_everywhere {
            self.ctx.workspace.read_everywhere();
        }
    }

    /// Plugs in the parking of the server cache of `endpoint` (a local server).
    pub fn set_parking(&mut self, endpoint: impl Into<String>, parking: Arc<dyn Parking>) {
        self.parking = Some((endpoint.into(), parking));
    }

    pub fn parking(&self) -> Option<Arc<dyn Parking>> {
        self.parking.as_ref().map(|(_, p)| p.clone())
    }

    /// Takes the slot for a request beside the conversation, from now on: the conversation's own
    /// next request waits for it. `None` when one is already running.
    fn beside(&self, model: &ModelSpec) -> Option<Beside> {
        let turn = self.aside.clone().try_lock_owned().ok()?;
        let parking = self
            .parking
            .as_ref()
            .filter(|(endpoint, _)| {
                *endpoint == endpoint_key(model) && self.session.estimated_prompt_tokens() >= PARK_MIN_TOKENS
            })
            .zip(self.session_key.clone())
            .map(|((_, parking), key)| (parking.clone(), key));
        Some(Beside { parking, _turn: turn })
    }

    /// Waits until the conversation has the server's slot back (see [`Self::beside`]).
    pub async fn slot_back(&self) {
        let _ = self.aside.lock().await;
    }

    /// Parks this conversation if it is worth it; returns the key to unpark with. `jobs`
    /// subagents are about to run on `endpoint`: fewer than its slots leave the slot that holds
    /// the conversation alone (the server gives each request a free slot), as many take them all.
    async fn park_main(&self, endpoint: &str, jobs: usize) -> Option<String> {
        let (parked_endpoint, parking) = self.parking.as_ref()?;
        let key = self.session_key.clone()?;
        if parked_endpoint != endpoint
            || jobs < self.parallel_limit_at(endpoint)
            || self.session.estimated_prompt_tokens() < PARK_MIN_TOKENS
        {
            return None;
        }
        parking.park(&key).await.then_some(key)
    }

    /// Saves this conversation's server cache to disk in the background, so that a server
    /// stopped later (`po unload`, a crash, a reboot) gives it back in seconds instead of reading
    /// it all again. False when there is nothing worth saving or no parking.
    pub fn park_in_background(&self) -> bool {
        let (Some((_, parking)), Some(key)) = (self.parking.as_ref(), self.session_key.clone()) else {
            return false;
        };
        if self.session.estimated_prompt_tokens() < PARK_MIN_TOKENS {
            return false;
        }
        let parking = parking.clone();
        let last = self.last_parked.clone();
        let aside = self.aside.clone();
        tokio::spawn(async move {
            let _turn = aside.lock().await;
            if parking.park(&key).await {
                *last.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
            }
        });
        true
    }

    /// Loads this conversation's saved cache back into a server that just came back (a restart,
    /// a crash, a model loaded again), in the background: the next request then reads only what
    /// is new. False when nothing was saved for it.
    pub fn unpark_in_background(&self) -> bool {
        let (Some((_, parking)), Some(key)) = (self.parking.as_ref(), self.session_key.clone()) else {
            return false;
        };
        let parking = parking.clone();
        let aside = self.aside.clone();
        tokio::spawn(async move {
            let _turn = aside.lock().await;
            parking.unpark(&key).await;
        });
        true
    }

    /// In a long turn, the conversation is saved between two steps every few minutes, while
    /// the server is free: a crash loses at most that much work to read again.
    async fn park_during_turn(&self, endpoint: &str) {
        let due = {
            let mut last = self.last_parked.lock().unwrap_or_else(|e| e.into_inner());
            // The clock starts with the first turn: a session that just opened has nothing new.
            let at = *last.get_or_insert_with(std::time::Instant::now);
            at.elapsed() >= PARK_DURING_TURN
        };
        // (a save against a crash, whatever runs beside: as if every slot were taken)
        if due && self.park_main(endpoint, usize::MAX).await.is_some() {
            *self.last_parked.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
        }
    }

    async fn unpark_main(&self, key: Option<String>) {
        if let (Some(key), Some((_, parking))) = (key, &self.parking) {
            parking.unpark(&key).await;
        }
    }

    /// Opens a folder outside the workspace for writing, changes there needing no approval: the
    /// user switched Po Labs on so that Po changes its own source without asking each time.
    pub fn open_for_changes(&mut self, dir: &std::path::Path) {
        self.ctx.workspace.allow_write(dir);
        let dir = po_tools::workspace::canonical(dir.to_path_buf());
        if !self.approved_dirs.contains(&dir) {
            self.approved_dirs.push(dir);
        }
    }

    /// Undoes [`open_for_changes`](Self::open_for_changes).
    pub fn close_for_changes(&mut self, dir: &std::path::Path) {
        self.ctx.workspace.forbid_write(dir);
        let dir = po_tools::workspace::canonical(dir.to_path_buf());
        self.approved_dirs.retain(|d| *d != dir);
    }

    /// A file change inside a folder opened with `open_for_changes`.
    /// A `goals` call: set, revise, justify. The checks are approved like the commands they are
    /// (once, here), then Po runs them without asking again.
    async fn goals_call(&mut self, id: &str, input: &Value, sink: &mut (impl FnMut(AgentEvent) + Send)) -> ToolOutcome {
        let action = input.get("action").and_then(Value::as_str).unwrap_or("set");
        sink(AgentEvent::ToolStarted { name: goals::TOOL.to_owned(), summary: action.to_owned() });
        let outcome = match action {
            "justify" => {
                let path = input.get("path").and_then(Value::as_str).unwrap_or("").trim().to_owned();
                let reason = input.get("reason").and_then(Value::as_str).unwrap_or("").trim().to_owned();
                match self.goals.as_mut() {
                    _ if path.is_empty() || reason.len() < 10 => ToolOutcome::error(id, "give `path` and a real `reason`"),
                    None => ToolOutcome::error(id, "no goals set yet"),
                    Some(goals) => {
                        goals.justified.push((path.clone(), reason.clone()));
                        sink(AgentEvent::Notice(po_i18n::t!("agent.goals.justified", path = path, reason = reason)));
                        ToolOutcome::ok(id, "noted: the user is told this test file was changed, and why")
                    }
                }
            }
            "set" | "revise" => match goals::parse_goals(input) {
                Err(why) => ToolOutcome::error(id, why),
                Ok(items) => {
                    let reason = input.get("reason").and_then(Value::as_str).unwrap_or("").trim().to_owned();
                    let replacing = self.goals.is_some();
                    if replacing && reason.len() < 10 {
                        ToolOutcome::error(id, "goals already set: to replace them use action=revise with a `reason` the user will read")
                    } else if !self.goals_allowed(&items).await {
                        ToolOutcome::error(id, "the user refused these checks - propose others")
                    } else {
                        let mut goals = if replacing { self.goals.take().unwrap_or_default() } else { goals::Goals::default() };
                        if replacing {
                            goals.revisions.push(reason.clone());
                            sink(AgentEvent::Notice(po_i18n::t!("agent.goals.revised", reason = reason)));
                        } else {
                            goals.protected = goals::protect(self.ctx.workspace.root(), &items);
                        }
                        let list: Vec<String> = items.iter().enumerate().map(|(i, g)| format!("{}. {}", i + 1, g.text)).collect();
                        sink(AgentEvent::Notice(po_i18n::t!("agent.goals.set", list = list.join(" · "))));
                        goals.items = items;
                        goals.verified = false;
                        self.goals = Some(goals);
                        ToolOutcome::ok(id, "goals recorded: build now; when you finish, Po runs the checks")
                    }
                }
            },
            other => ToolOutcome::error(id, format!("unknown action `{other}`: set, revise or justify")),
        };
        sink(AgentEvent::ToolFinished {
            name: goals::TOOL.to_owned(),
            summary: if outcome.is_error { outcome.content.lines().next().unwrap_or_default().to_owned() } else { action.to_owned() },
            is_error: outcome.is_error,
        });
        // Set or revised: the new goals reach the terminal and the phone at once, so a list left
        // from the previous task is replaced rather than lingering.
        if !outcome.is_error {
            sink(AgentEvent::Goals(self.goal_states()));
        }
        outcome
    }

    /// Checks are commands Po will run: refused if the shell refuses them, approved once by the
    /// user if one of them would be asked about, free otherwise.
    async fn goals_allowed(&self, items: &[goals::Goal]) -> bool {
        let verdicts: Vec<Permission> = items.iter().map(|g| po_tools::shell::classify(&g.check)).collect();
        if verdicts.contains(&Permission::Deny) {
            return false;
        }
        if !verdicts.contains(&Permission::Ask) || self.work_mode.get().gate() == Gate::Allow {
            return true;
        }
        let checks: Vec<&str> = items.iter().map(|g| g.check.as_str()).collect();
        let input = json!({"command": checks.join("\n")});
        let _turn = self.approvals.lock().await;
        self.approver.approve("bash", &input).await
    }

    /// Runs the checks of the goals, shows them, and says what follows.
    /// Runs each goal's check once, records its verdict on the goal and tells the terminal and
    /// the phone at once (the marks turn green live). Shared by the auto-mode verification and
    /// the builder-mode check made for display only.
    async fn run_goal_checks(&mut self, sink: &mut (impl FnMut(AgentEvent) + Send)) -> Vec<goals::CheckResult> {
        let Some(goals) = self.goals.clone() else { return Vec::new() };
        let mut results = Vec::new();
        for (i, goal) in goals.items.iter().enumerate() {
            sink(AgentEvent::ToolStarted { name: "bash".into(), summary: goal.check.clone() });
            let input = json!({"command": goal.check, "timeout_seconds": 600});
            let outcome = self.registry.dispatch(&format!("goal-check-{i}"), "bash", input, &self.ctx).await;
            sink(AgentEvent::ToolFinished {
                name: "bash".into(),
                summary: outcome.display.clone().unwrap_or_else(|| outcome.content.lines().next().unwrap_or_default().to_owned()),
                is_error: outcome.is_error,
            });
            let output: String = outcome.content.chars().rev().take(1500).collect::<Vec<_>>().into_iter().rev().collect();
            results.push(goals::CheckResult { goal: goal.text.clone(), check: goal.check.clone(), passed: !outcome.is_error, output });
        }
        if let Some(entry) = self.goals.as_mut() {
            for (goal, result) in entry.items.iter_mut().zip(&results) {
                goal.passed = Some(result.passed);
            }
        }
        sink(AgentEvent::Goals(self.goal_states()));
        results
    }

    /// Outside auto mode the goals are not enforced, but they are not left "pending" either:
    /// when the model hands back, Po runs their checks once and shows where each stands. Met
    /// goals are then done (cleared at the next message, as in auto mode); the model is not sent
    /// back to work.
    async fn check_goals_for_display(&mut self, sink: &mut (impl FnMut(AgentEvent) + Send)) {
        let results = self.run_goal_checks(sink).await;
        let passed = results.iter().filter(|r| r.passed).count();
        let total = results.len();
        if total == 0 {
            return;
        }
        if passed == total {
            if let Some(goals) = self.goals.as_mut() {
                goals.verified = true;
            }
            sink(AgentEvent::Notice(po_i18n::t!("agent.goals.met", passed = passed, total = total)));
        } else {
            let missing: Vec<String> = results.iter().filter(|r| !r.passed).map(|r| r.goal.clone()).collect();
            sink(AgentEvent::Notice(po_i18n::t!("agent.goals.not_met", passed = passed, total = total, missing = missing.join(" · "))));
        }
    }

    async fn verify_goals(&mut self, sink: &mut (impl FnMut(AgentEvent) + Send)) -> GoalsOutcome {
        let Some(goals) = self.goals.clone() else { return GoalsOutcome::Met };
        let results = self.run_goal_checks(sink).await;
        let tampered = goals::tampered(&goals, self.ctx.workspace.root());
        let passed = results.iter().filter(|r| r.passed).count();
        let total = results.len();
        let entry = self.goals.as_mut().expect("goals present");
        if passed == total && tampered.is_empty() {
            entry.verified = true;
            sink(AgentEvent::Notice(po_i18n::t!("agent.goals.met", passed = passed, total = total)));
            for (path, reason) in &entry.justified {
                sink(AgentEvent::Notice(po_i18n::t!("agent.goals.justified", path = path, reason = reason)));
            }
            return GoalsOutcome::Met;
        }
        entry.rounds += 1;
        let round = entry.rounds;
        if !tampered.is_empty() {
            sink(AgentEvent::Notice(po_i18n::t!("agent.goals.tampered", files = tampered.join(", "))));
        }
        if round > goals::MAX_ROUNDS {
            let missing: Vec<String> = results.iter().filter(|r| !r.passed).map(|r| r.goal.clone()).collect();
            sink(AgentEvent::LoopWarning {
                message: po_i18n::t!("agent.goals.not_met", passed = passed, total = total, missing = missing.join(" · ")).to_owned(),
            });
            return GoalsOutcome::GiveUp;
        }
        sink(AgentEvent::Notice(po_i18n::t!("agent.goals.again", passed = passed, total = total, round = round, max = goals::MAX_ROUNDS)));
        let root = self.ctx.workspace.root();
        let changes: Vec<(String, Option<String>)> =
            tampered.iter().map(|path| (path.clone(), goals::what_changed(entry, root, path))).collect();
        GoalsOutcome::Again(goals::failure_prompt(&results, &changes, round))
    }

    fn pre_approved(&self, name: &str, input: &Value) -> bool {
        if !matches!(name, "edit" | "write") || self.approved_dirs.is_empty() {
            return false;
        }
        let Some(path) = input.get("path").and_then(Value::as_str) else {
            return false;
        };
        self.ctx.workspace.resolve(path).is_ok_and(|resolved| self.approved_dirs.iter().any(|d| resolved.starts_with(d)))
    }

    /// The task goals as they stand, for saving with the session. Empty when none were set.
    pub fn goals_snapshot(&self) -> (Vec<goals::Goal>, bool) {
        self.goals.as_ref().map(|g| (g.items.clone(), g.verified)).unwrap_or_default()
    }

    /// Restores the task goals a resumed session carried, so they show again. Only the goals and
    /// their verdicts come back; the turn-internal guards (protected test files) start fresh.
    pub fn restore_goals(&mut self, items: Vec<goals::Goal>, verified: bool) {
        if items.is_empty() {
            self.goals = None;
        } else {
            // Goals still to meet guard the test files again, as they stand now: the model must
            // not be able to weaken a test after a restart without it being seen.
            let protected = if verified { Vec::new() } else { goals::protect(self.ctx.workspace.root(), &items) };
            self.goals = Some(goals::Goals { items, verified, protected, ..Default::default() });
        }
    }

    /// The goals of the task in progress, in order, each with where it last stood. Empty when
    /// none were set: the terminal and the phone show them so the user follows what the turn
    /// works toward and what is already proven.
    pub fn goal_states(&self) -> Vec<(String, Option<bool>)> {
        self.goals
            .as_ref()
            .map(|g| g.items.iter().map(|goal| (goal.text.clone(), goal.passed)).collect())
            .unwrap_or_default()
    }

    /// Delivers a message the user typed while the agent was working, at a safe point: after the
    /// tool results, before the model thinks again. It joins the results message, so the model
    /// reads it right away instead of at the end of the whole turn.
    pub fn inject_user_message(&mut self, text: &str) {
        self.user_waiting.store(false, Ordering::Relaxed);
        let block = ContentBlock::text(format!("{}\n\n{}", text.trim(), session::INJECTED_NOTE));
        match self.session.messages.last_mut() {
            Some(last) if last.role == po_core::Role::User => last.content.push(block),
            _ => self.session.push(Message { role: po_core::Role::User, content: vec![block] }),
        }
    }

    /// Note attached to the user's next request (a setting that changes the model's behavior,
    /// for example).
    pub fn add_context(&mut self, text: impl Into<String>) {
        self.pending_context.push(text.into());
    }

    /// During a turn, at a safe point: the notes waiting for the next request (the output of a
    /// `!command` the user ran meanwhile) go into the turn now.
    pub fn deliver_context_now(&mut self) {
        if !self.pending_context.is_empty() {
            let text = std::mem::take(&mut self.pending_context).join("\n\n");
            self.inject_user_message(&text);
        }
    }

    /// Gives the agent what the host perceives (see [`awareness`]): from then on the model is told
    /// about the harness, when it changes (unless the `awareness` setting is off).
    pub fn set_senses(&mut self, senses: Arc<dyn awareness::Senses>) {
        self.senses = Some(senses);
    }

    /// Works with a pack (each role's model), or with one model again (`None`).
    pub fn set_pack(&mut self, pack: Option<pack::Pack>) {
        self.pack = pack;
        self.pack_ready = None;
        self.pack_failed = None;
        self.auto_turn.clear();
        self.auto_said.clear();
    }

    pub fn pack(&self) -> Option<&pack::Pack> {
        self.pack.as_ref()
    }

    /// Plugs in what starts the pack's models.
    pub fn set_switcher(&mut self, switcher: Arc<dyn pack::Switcher>) {
        self.switcher = Some(switcher);
    }

    /// Where the copies of the workspace a replay works in are made: a task a pack's model does
    /// can then be replayed by other models (`/replay`).
    pub fn set_replay_root(&mut self, root: impl Into<std::path::PathBuf>) {
        self.replay_root = Some(root.into());
    }
    /// Offers the task `id` starts for a replay by other models, when the user can be asked and
    /// another model can do it: its starting point is copied first. `None`: no offer.
    async fn offer_replay(&mut self, index: usize, id: &str, role: pack::Role, model: &str, sink: &mut (impl FnMut(AgentEvent) + Send)) -> Option<ReplayBase> {
        let root = self.replay_root.clone()?;
        let switcher = self.switcher.clone()?;
        if self.asker.is_none() || self.ctx.workspace.remote().is_some() {
            return None;
        }
        let pack = self.pack.as_ref()?;
        let key = |name: &str| name.rsplit(['/', '\\']).next().unwrap_or(name).trim_end_matches(".gguf").to_lowercase();
        // The pack's models first, then the others the PC can start.
        let mut choices: Vec<String> = Vec::new();
        for name in pack.models.iter().map(|m| m.id.clone()).chain(switcher.choices().await) {
            if key(&name) != key(model) && !choices.iter().any(|c| key(c) == key(&name)) {
                choices.push(name);
            }
        }
        if choices.is_empty() {
            return None;
        }
        let safe: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect();
        let dir = root.join(safe);
        let (workspace, base) = (self.ctx.workspace.root().to_path_buf(), dir.join("base"));
        let copied = tokio::task::spawn_blocking(move || po_tools::replica::copy(&workspace, &base, true))
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        if let Err(reason) = copied {
            let _ = std::fs::remove_dir_all(&dir);
            sink(AgentEvent::Notice(po_i18n::t!("replay.snapshot_failed", reason = reason)));
            return None;
        }
        po_tools::checkpoint::set_apart(&dir, true);
        replay::desk().open(id, role, model, choices);
        sink(AgentEvent::Replay);
        Some(ReplayBase { index, call_id: id.to_owned(), role, dir })
    }

    /// The `task` call `input` made ready for `model_id`, in the copy `dir`.
    fn replay_job(&mut self, id: &str, input: &Value, model_id: &str, dir: &std::path::Path, sink: &mut (impl FnMut(AgentEvent) + Send)) -> Result<SubagentJob, String> {
        let mut input = input.clone();
        if let Some(fields) = input.as_object_mut() {
            fields.remove("resume");
            fields.remove("background");
        }
        self.pack_subagent = Some(model_id.to_owned());
        let prepared = self.prepare_subagent(id, &input, sink);
        self.pack_subagent = None;
        let (mut job, _) = prepared.map_err(|outcome| outcome.content)?;
        job.ctx.workspace = job.ctx.workspace.moved_to(dir);
        job.task.push_str(&format!(
            "\n\n[The project is in {}: work there, on its files, with paths relative to it.]",
            job.ctx.workspace.root().display()
        ));
        job.resume_from = None;
        job.pause = None;
        Ok(job)
    }

    /// The first run of a task offered for a replay is over: if the user took the offer up, waits
    /// for the models chosen, has them do the task again each in its copy, then asks which result
    /// to keep - the one returned, its files put in the project.
    async fn replay(&mut self, base: ReplayBase, first: SubagentResult, input: &Value, sink: &mut (impl FnMut(AgentEvent) + Send)) -> SubagentResult {
        let desk = replay::desk();
        let call_id = base.call_id.clone();
        let taken = desk.first_done(&call_id);
        sink(AgentEvent::Replay);
        if !taken {
            return first;
        }
        let first_name = desk.offer().map(|o| o.model).unwrap_or_else(|| first.model.display_name.clone());
        if !desk.decided(&call_id) {
            sink(AgentEvent::Notice(po_i18n::t!("replay.waiting", model = first_name)));
        }
        let verdict = desk.verdict(&call_id).await;
        let offer = match desk.offer() {
            Some(offer) if verdict == replay::Verdict::Go => offer,
            _ => {
                sink(AgentEvent::Notice(po_i18n::t!("replay.cancelled", model = first_name)));
                return first;
            }
        };
        let Some(switcher) = self.switcher.clone() else { return first };
        let total = offer.picked.len();
        desk.set_stage(&call_id, replay::Stage::Running { done: 0, total });
        sink(AgentEvent::Replay);

        // One copy of the starting point per model.
        let mut planned: Vec<(String, std::path::PathBuf)> = Vec::new();
        for (n, name) in offer.picked.iter().enumerate() {
            let (from, to) = (base.dir.join("base"), base.dir.join(format!("r{}", n + 1)));
            let copied = {
                let to = to.clone();
                tokio::task::spawn_blocking(move || po_tools::replica::copy(&from, &to, false)).await.unwrap_or_else(|e| Err(e.to_string()))
            };
            match copied {
                Ok(_) => planned.push((name.clone(), to)),
                Err(reason) => sink(AgentEvent::Notice(po_i18n::t!("replay.not_started", model = name, reason = reason))),
            }
        }
        // Together only when the cards hold them all beside the models loaded.
        let mut together = offer.parallel && planned.len() > 1;
        if together {
            for (name, _) in &planned {
                if switcher.how(name).await == pack::SwitchHow::Replaced {
                    together = false;
                }
            }
            if !together {
                sink(AgentEvent::Notice(po_i18n::t!("replay.serial_fallback").to_owned()));
            }
        }
        let mut runs: Vec<ReplayRun> = Vec::new();
        let mut done = 0;
        if together {
            let mut ready: Vec<(String, std::path::PathBuf, String)> = Vec::new();
            for (name, dir) in planned {
                match self.switch_to(&switcher, &name, base.role, sink).await {
                    Ok(id) => ready.push((name, dir, id)),
                    Err(reason) => sink(AgentEvent::Notice(po_i18n::t!("replay.not_started", model = name, reason = reason))),
                }
            }
            let mut jobs = Vec::new();
            for (n, (name, dir, id)) in ready.into_iter().enumerate() {
                // Started beside the others, but one may have pushed another out after all.
                if self.router.get(&id).is_none() {
                    sink(AgentEvent::Notice(po_i18n::t!("replay.not_started", model = name, reason = "-")));
                    continue;
                }
                match self.replay_job(&format!("{call_id}-r{}", n + 1), input, &id, &dir, sink) {
                    Ok(job) => {
                        sink(AgentEvent::Notice(po_i18n::t!("replay.start", model = name)));
                        self.replay_started(&job, input);
                        jobs.push((name, dir, job));
                    }
                    Err(reason) => sink(AgentEvent::Notice(po_i18n::t!("replay.not_started", model = name, reason = reason))),
                }
            }
            let ledger = self.ledger.clone();
            let results = futures_util::future::join_all(jobs.into_iter().map(|(name, dir, job)| {
                let ledger = ledger.clone();
                async move {
                    let _shared = ledger.map(|l| l.take(&endpoint_key(&job.model)));
                    let started = std::time::Instant::now();
                    let result = run_subagent(job).await;
                    (name, dir, result, started.elapsed().as_secs())
                }
            }))
            .await;
            for (name, dir, result, seconds) in results {
                runs.push(ReplayRun { name, dir: Some(dir), result, seconds });
            }
        } else {
            for (n, (name, dir)) in planned.into_iter().enumerate() {
                let id = match self.switch_to(&switcher, &name, base.role, sink).await {
                    Ok(id) => id,
                    Err(reason) => {
                        sink(AgentEvent::Notice(po_i18n::t!("replay.not_started", model = name, reason = reason)));
                        done += 1;
                        desk.set_stage(&call_id, replay::Stage::Running { done, total });
                        sink(AgentEvent::Replay);
                        continue;
                    }
                };
                match self.replay_job(&format!("{call_id}-r{}", n + 1), input, &id, &dir, sink) {
                    Ok(job) => {
                        sink(AgentEvent::Notice(po_i18n::t!("replay.start", model = name)));
                        self.replay_started(&job, input);
                        let _shared = self.ledger.clone().map(|l| l.take(&endpoint_key(&job.model)));
                        let started = std::time::Instant::now();
                        let result = run_subagent(job).await;
                        runs.push(ReplayRun { name, dir: Some(dir), result, seconds: started.elapsed().as_secs() });
                    }
                    Err(reason) => sink(AgentEvent::Notice(po_i18n::t!("replay.not_started", model = name, reason = reason))),
                }
                done += 1;
                desk.set_stage(&call_id, replay::Stage::Running { done, total });
                sink(AgentEvent::Replay);
            }
        }

        // What each did, from the same starting point.
        let base_dir = base.dir.join("base");
        let workspace = self.ctx.workspace.root().to_path_buf();
        let mut kept: Vec<(ReplayRun, Vec<po_tools::replica::Change>)> = Vec::new();
        let first_changes = po_tools::replica::changes(&base_dir, &workspace, true, 60);
        for run in runs {
            for (usage, elapsed) in &run.result.calls {
                self.session.record(&run.result.model.id, *usage, &run.result.model.pricing, *elapsed);
            }
            let changes = po_tools::replica::changes(&base_dir, run.dir.as_deref().unwrap_or(&workspace), false, 60);
            if run.result.outcome.is_error {
                sink(AgentEvent::Notice(po_i18n::t!("replay.failed_run", model = run.name)));
                continue;
            }
            sink(AgentEvent::Notice(po_i18n::t!("replay.finished", model = run.name, s = run.seconds, files = changes.len())));
            kept.push((run, changes));
        }
        if kept.is_empty() {
            sink(AgentEvent::Notice(po_i18n::t!("replay.cancelled", model = first_name)));
            return first;
        }
        let Some(asker) = self.asker.clone() else { return first };
        desk.set_stage(&call_id, replay::Stage::Comparing);
        sink(AgentEvent::Replay);
        let option = |label: String, changes: &[po_tools::replica::Change], result: &SubagentResult| {
            let line: String = result.outcome.content.trim().lines().next().unwrap_or("").chars().take(80).collect();
            question::QuestionOption {
                label,
                description: po_i18n::t!(
                    "replay.option.desc",
                    files = changes.len(),
                    added = changes.iter().map(|c| c.added).sum::<usize>(),
                    removed = changes.iter().map(|c| c.removed).sum::<usize>(),
                    line = line
                ),
                preview: Some(replay_preview(changes, result)),
            }
        };
        let mut options = vec![option(po_i18n::t!("replay.option.first", model = first_name), &first_changes, &first)];
        options.extend(kept.iter().map(|(run, changes)| option(run.name.clone(), changes, &run.result)));
        let question = question::Question { question: po_i18n::t!("replay.ask").to_owned(), options };
        let answer = {
            let approvals = self.approvals.clone();
            let _turn = approvals.lock().await;
            asker.ask(&question).await
        };
        let (_, shown) = question::outcome(&question, &answer);
        sink(AgentEvent::Asked { question: question.question.clone(), answer: shown });
        // The user's choice is a vote: the result kept wins, the others shown lose.
        if let Some(question::Answer::Choice(n)) = answer
            && n <= kept.len()
        {
            let mut shown: Vec<String> = vec![first.model.id.clone()];
            shown.extend(kept.iter().map(|(run, _)| run.result.model.id.clone()));
            let winner = shown.remove(n);
            reliability::record_vote(base.role, &winner, &shown);
        }
        let chosen = match answer {
            Some(question::Answer::Choice(n)) if n > 0 && n <= kept.len() => n - 1,
            _ => {
                sink(AgentEvent::Notice(po_i18n::t!("replay.kept_first", model = first_name)));
                return first;
            }
        };
        let (run, _) = kept.swap_remove(chosen);
        let winner = run.dir.clone().unwrap_or_else(|| workspace.clone());
        let applied = {
            let (base_dir, workspace) = (base_dir.clone(), workspace.clone());
            tokio::task::spawn_blocking(move || po_tools::replica::apply(&base_dir, &workspace, &winner, po_tools::checkpoint::remember))
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
        };
        match applied {
            Ok(files) => {
                sink(AgentEvent::Notice(if files.is_empty() {
                    po_i18n::t!("replay.kept_same", model = run.name)
                } else {
                    po_i18n::t!("replay.kept", model = run.name, files = files.len())
                }));
                let mut result = run.result;
                result.outcome.tool_use_id = call_id.clone();
                result.outcome.content = format!(
                    "[The user had this task done again by other models, each from the same starting point, and kept the result of {}: the project's files are as it left them.]\n\n{}",
                    run.name, result.outcome.content
                );
                result.calls.clear();
                result
            }
            Err(reason) => {
                sink(AgentEvent::Notice(po_i18n::t!("replay.apply_failed", reason = reason)));
                first
            }
        }
    }

    /// A replay's run is shown with the other subagents, by the model doing it.
    fn replay_started(&self, job: &SubagentJob, input: &Value) {
        if let Some(monitor) = &self.monitor {
            let _ = monitor.send(SubagentUpdate::Started {
                id: job.card.clone(),
                agent: job.agent.clone(),
                model: job.model.display_name.clone(),
                task: input.get("task").and_then(Value::as_str).unwrap_or("").to_owned(),
                background: false,
            });
        }
    }

    /// The model of the pack that does `role` made ready (started if it was not), its name in the
    /// router; `None` without a pack, or when it could not start (the work goes on with the
    /// models served). Said as it happens: started beside the others, or in their place.
    async fn pack_model(&mut self, role: pack::Role, target: String, sink: &mut (impl FnMut(AgentEvent) + Send)) -> Option<String> {
        self.pack.as_ref()?;
        let switcher = self.switcher.clone()?;
        // Wait while a script holds the local engine (`po hold`), never loading behind its back.
        self.wait_out_engine_hold(&target, sink).await;
        if let Some((name, id, at)) = &self.pack_ready
            && *name == target
            && at.elapsed() < PACK_READY_FOR
            && self.router.get(id).is_some()
            && !self.router.is_disabled(id)
        {
            return Some(id.clone());
        }
        if self.pack_failed.as_ref().is_some_and(|(name, at)| *name == target && at.elapsed() < PACK_RETRY_AFTER) {
            return None;
        }
        match self.switch_to(&switcher, &target, role, sink).await {
            Ok(id) => {
                self.pack_failed = None;
                self.pack_ready = Some((target, id.clone(), std::time::Instant::now()));
                Some(id)
            }
            Err(reason) => {
                let instead = self.session_model().map(|m| m.display_name).unwrap_or_default();
                sink(AgentEvent::PackSwitch { role, model: target.clone(), stage: pack::SwitchStage::Failed { reason, instead } });
                self.pack_ready = None;
                self.pack_failed = Some((target, std::time::Instant::now()));
                None
            }
        }
    }

    /// Has `target` served, beside the models loaded or in their place, and known to the router:
    /// said in the session as it goes. Returns its identifier.
    async fn switch_to(
        &mut self,
        switcher: &Arc<dyn pack::Switcher>,
        target: &str,
        role: pack::Role,
        sink: &mut (impl FnMut(AgentEvent) + Send),
    ) -> Result<String, String> {
        let how = switcher.how(target).await;
        if how == pack::SwitchHow::Replaced {
            // The models stopped to make room may be serving subagents in the background: they end first.
            while self.background.iter().any(|job| !job.handle.is_finished()) {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            }
        }
        if how != pack::SwitchHow::Already {
            sink(AgentEvent::PackSwitch { role, model: target.to_owned(), stage: pack::SwitchStage::Loading { how } });
        }
        let started = std::time::Instant::now();
        let switched = switcher.ready(target).await?;
        for (spec, provider) in switched.added {
            self.providers.insert(spec.id.clone(), provider);
            self.router.add_model(spec);
        }
        for gone in switched.gone.iter().filter(|g| **g != switched.id) {
            self.router.remove_model(gone);
        }
        self.router.enable_model(&switched.id);
        if switched.how != pack::SwitchHow::Already {
            sink(AgentEvent::PackSwitch {
                role,
                model: target.to_owned(),
                stage: pack::SwitchStage::Ready { seconds: started.elapsed().as_secs() },
            });
        }
        Ok(switched.id)
    }

    /// Starts the pack's model for the next turn (the default one, unless the turn's role has its
    /// own) and pins it: picking a pack starts its first model at once, as picking a model does.
    /// One of its models running already is taken as it is: choosing a pack stops none of its own.
    pub async fn ready_pack(&mut self, sink: &mut (impl FnMut(AgentEvent) + Send)) -> Option<String> {
        let role = pack::Role::of_turn(self.work_mode.get() == work_mode::WorkMode::Plan);
        let pack = self.pack.as_ref()?;
        let (default, names) = (pack.default.clone(), pack.models.iter().map(|m| m.id.clone()).collect::<Vec<_>>());
        let wanted = pack.model_for(role).to_owned();
        let loaded = match &self.switcher {
            Some(switcher) => switcher.loaded(&names).await,
            None => Vec::new(),
        };
        let running = [&wanted, &default].into_iter().find(|m| loaded.contains(m)).or(loaded.first()).cloned();
        let target = match running {
            Some(model) => model,
            None => self.pack_target(role, false, sink).await?,
        };
        let id = self.pack_model(role, target, sink).await?;
        self.router.pin(Some(id.clone()));
        Some(id)
    }

    /// The model the pack gives `role`: the one set for it, or in auto mode the one that did best
    /// (see [`pack::auto_choice`]) - for a turn's role, kept until the turn ends; for a subagent,
    /// now and then a model little seen in the role, unless starting it would stop the models
    /// loaded. An auto choice is said in the session when the role changes hands.
    async fn pack_target(&mut self, role: pack::Role, subagent: bool, sink: &mut (impl FnMut(AgentEvent) + Send)) -> Option<String> {
        let pack = self.pack.as_ref()?;
        if !pack.auto {
            return Some(pack.model_for(role).to_owned());
        }
        if !subagent && let Some(model) = self.auto_turn.get(&role) {
            return Some(model.clone());
        }
        let book = reliability::load();
        let explore = subagent && (self.auto_tasks.get(&role).copied().unwrap_or(0) + 1).is_multiple_of(pack::EXPLORE_EVERY);
        let (mut model, mut why) = pack::auto_choice(pack, role, &book, explore);
        if why == pack::AutoWhy::Explore
            && let Some(switcher) = &self.switcher
            && switcher.how(&model).await == pack::SwitchHow::Replaced
        {
            (model, why) = pack::auto_choice(pack, role, &book, false);
        }
        let set = pack.model_for(role).to_owned();
        // The turn's own model: one scoring better is no reason to stop the one set for the role
        // while it runs, and make the user wait for a load they did not ask for.
        if !subagent
            && matches!(why, pack::AutoWhy::Better { .. })
            && let Some(switcher) = &self.switcher
            && !switcher.loaded(std::slice::from_ref(&set)).await.is_empty()
            && switcher.how(&model).await == pack::SwitchHow::Replaced
        {
            self.auto_turn.insert(role, set.clone());
            if self.auto_said.insert(role, set.clone()).as_ref() != Some(&set) {
                sink(AgentEvent::Notice(po_i18n::t!("pack.auto.kept", role = role.label(), model = set, better = model)));
            }
            return Some(set);
        }
        if subagent {
            *self.auto_tasks.entry(role).or_insert(0) += 1;
        } else {
            self.auto_turn.insert(role, model.clone());
        }
        // Said when the role changes hands; the model set taking it first goes without saying.
        let said = self.auto_said.get(&role);
        if said != Some(&model) && !(said.is_none() && why == pack::AutoWhy::Set) || why == pack::AutoWhy::Explore {
            sink(AgentEvent::Notice(pack::describe_auto(role, &model, &why, &set)));
        }
        if why == pack::AutoWhy::Explore {
            // The next task of the role is said again when it goes back.
            self.auto_said.remove(&role);
        } else {
            self.auto_said.insert(role, model.clone());
        }
        Some(model)
    }

    /// The role a pack gives the subagent a `task` call asks for, when the user did not choose a
    /// model for it.
    fn pack_role_of_call(&self, input: &Value) -> Option<pack::Role> {
        self.pack.as_ref()?;
        let name = input
            .get("agent")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| input.get("class").and_then(Value::as_str).map(|c| legacy_role(c).to_owned()))
            .unwrap_or_else(|| "explorer".to_owned());
        let profile = self.profiles.iter().find(|p| p.name == name)?;
        if self.model_choice(profile) != "session" {
            return None;
        }
        Some(pack::Role::of_subagent(&profile.name, profile.class()))
    }

    /// Where the snags of the session are handed, for the host to write them down. The agent
    /// does no disk work of its own for this.
    pub fn set_friction_recorder(&mut self, recorder: awareness::FrictionRecorder) {
        self.friction_recorder = Some(recorder);
    }

    /// A snag met: handed to the host's journal, bounded, with no file contents.
    fn friction(&self, kind: awareness::FrictionKind, key: impl Into<String>, detail: &str) {
        let Some(recorder) = &self.friction_recorder else { return };
        recorder(&awareness::Friction {
            kind,
            key: key.into(),
            detail: detail.chars().take(200).collect(),
            // The model that is answering this turn, not the one the session would pick now.
            model: self.orchestrator.as_ref().map(|m| m.id.clone()).or_else(|| self.session_model().map(|m| m.id)).unwrap_or_default(),
            session: self.session_key.clone(),
        });
    }

    /// A new conversation begins (`/new`, `/resume`): what was told of the old one, and its
    /// questions set aside and failures, mean nothing here, and the base facts are told again.
    pub fn reset_awareness(&mut self) {
        self.announced_state.clear();
        self.deferred.clear();
        self.failures.clear();
        self.turn_no = 0;
        self.last_turn_end = None;
        self.pending_state = None;
    }

    /// What Po perceives now. `None` when the host gave no senses.
    async fn gather_state(&self) -> Option<awareness::SelfState> {
        let senses = self.senses.clone()?;
        let model = self.session_model();
        let interface = senses.interface();
        Some(awareness::SelfState {
            mode: self.work_mode.get().label().to_owned(),
            interface: Some(interface),
            phone_connected: (interface != awareness::Interface::Headless).then(|| senses.phone_connected()),
            other_models: senses.other_models(model.as_ref().map_or("", |m| m.id.as_str())).await,
            context_step: model.as_ref().and_then(|m| awareness::context_step(self.estimated_request_tokens(), m.context_window)),
            background: self.background.iter().filter(|job| !job.handle.is_finished()).count(),
            failing: awareness::repeated_failures(&self.failures, self.turn_no),
            refused_files: self.refused_files.clone(),
            jobs: self.job_lines(),
            hints: model.map(|m| senses.friction_hints(&m.id)).unwrap_or_default(),
            reminders: Vec::new(),
            away_minutes: None,
        })
    }

    /// The jobs of this project as the model is told of them: running, or how they ended.
    fn job_lines(&self) -> Vec<String> {
        let root = self.ctx.workspace.root().display().to_string();
        po_tools::jobs::list()
            .into_iter()
            .filter(|(job, _)| same_dir(&job.cwd, &root))
            .map(|(job, state)| {
                let how = match state {
                    po_tools::jobs::State::Running => "running".to_owned(),
                    po_tools::jobs::State::Ended(Some(code)) => format!("ended, code {code}"),
                    po_tools::jobs::State::Ended(None) => "ended".to_owned(),
                    po_tools::jobs::State::Stopped => "stopped".to_owned(),
                };
                format!("job[{}]: {how} - {} (`jobs` to read its output)", job.id, job.label)
            })
            .collect()
    }

    /// What `/state` shows: the state as the model last read it, as it stands now, and what it
    /// would be told at its next turn.
    pub async fn state_view(&self) -> Option<StateView> {
        let current = self.gather_state().await?.render();
        let next = awareness::block(&awareness::diff(&self.announced_state, &current));
        Some(StateView { announced: self.announced_state.clone(), current, next, enabled: self.awareness })
    }

    /// Start of a turn: time passes for the questions set aside, and the model is told what
    /// changed in the state, ahead of the user's message. Only the difference: a state repeated
    /// each turn would cost tokens for nothing.
    async fn announce_state(&mut self) {
        self.turn_no += 1;
        // From the end of the last turn: a long autonomous turn is not the user being away.
        let away = self.last_turn_end.and_then(|at| awareness::SelfState::away_for(at.elapsed()));
        let mut reminders = Vec::new();
        for deferred in &mut self.deferred {
            if deferred.tick() {
                reminders.push((deferred.question.clone(), deferred.turns));
            }
        }
        self.deferred.retain(|d| !d.exhausted());
        self.failures.retain(|f| f.turn + 1 >= self.turn_no);
        if !self.awareness {
            return;
        }
        let Some(mut state) = self.gather_state().await else { return };
        state.reminders = reminders;
        state.away_minutes = away;
        let rendered = state.render();
        let mut lines = awareness::diff(&self.announced_state, &rendered);
        self.announced_state = rendered;
        lines.extend(state.events());
        self.pending_state = awareness::block(&lines);
    }

    /// What is worth telling the model in the middle of a turn, joined to the next tool results:
    /// the phone coming or going, the context passing 90 %. Rare and short on purpose.
    fn mid_turn_note(&mut self, used: u32, window: u32) -> Option<String> {
        let senses = self.senses.clone().filter(|_| self.awareness)?;
        let interface = senses.interface();
        let now = awareness::SelfState {
            phone_connected: (interface != awareness::Interface::Headless).then(|| senses.phone_connected()),
            context_step: awareness::context_step(used, window).filter(|step| *step >= 90),
            jobs: self.job_lines(),
            ..Default::default()
        };
        let mut told = Vec::new();
        for line in now.render() {
            let key = awareness::key_of(&line).to_owned();
            match self.announced_state.iter_mut().find(|known| awareness::key_of(known) == key) {
                Some(known) if *known == line => {}
                Some(known) => {
                    *known = line.clone();
                    told.push(line);
                }
                None => {
                    self.announced_state.push(line.clone());
                    told.push(line);
                }
            }
        }
        awareness::block(&told)
    }

    /// A note Po adds in the middle of a turn (a turn going on past its round-trip bound): it
    /// joins the message that already stands at the end when that is a user one - tool results, a
    /// message the user sent during the turn - so the model reads the results and Po's instruction
    /// in one exchange, and two messages in a row never reach the provider.
    fn push_turn_note(&mut self, text: &str) {
        let block = ContentBlock::text(text);
        match self.session.messages.last_mut() {
            Some(last) if last.role == po_core::Role::User => last.content.push(block),
            _ => self.session.push(Message::user(text)),
        }
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// The registry changes mid-session when an MCP server is plugged in or removed. The tool
    /// list is part of the prefix sent to the model: changing it costs one prompt reread.
    pub fn registry_mut(&mut self) -> &mut Registry {
        &mut self.registry
    }

    /// Estimated size of a full request: history, system prompt, tool declarations, and the
    /// overhead the server already reported for this conversation on this model.
    pub fn estimated_request_tokens(&self) -> u32 {
        self.prompt_for_routing()
    }

    /// Detailed distribution of tokens across the request prompt.
    pub fn context_breakdown(&self) -> session::ContextBreakdown {
        let (model_id, tools) = match self.orchestrator.as_ref() {
            Some(model) => (model.id.as_str(), session::tools_tokens(&self.main_tools(model))),
            None => ("", session::tools_tokens(&self.registry.specs())),
        };
        self.session.context_breakdown(model_id, tools)
    }

    /// What the next request will weigh, worked out *without* asking the router which model will
    /// answer: the size is what the choice depends on, so it cannot depend on the choice. The
    /// tools of the model already orchestrating are counted; before it, those of the registry.
    fn compaction_target_window(&self) -> u32 {
        if let Some(pinned) = self.router.pinned().and_then(|p| self.router.get(p)) {
            return pinned.context_window;
        }
        if let Some(orchestrator) = &self.orchestrator {
            return orchestrator.context_window;
        }
        if self.router.mode().prefers_local(TaskClass::Orchestration) {
            let local_max = self
                .router
                .models()
                .iter()
                .filter(|m| m.is_local())
                .map(|m| m.context_window)
                .max()
                .unwrap_or(0);
            if local_max > 0 {
                return local_max;
            }
        }
        self.router
            .models()
            .iter()
            .map(|model| model.context_window)
            .max()
            .unwrap_or(0)
    }

    fn prompt_for_routing(&self) -> u32 {
        match self.orchestrator.as_ref() {
            Some(model) => self.session.request_tokens(&model.id, session::tools_tokens(&self.main_tools(model))),
            None => self.session.request_tokens("", session::tools_tokens(&self.registry.specs())),
        }
    }

    /// Tokens a request on `model` may still write, given what its prompt already weighs
    /// (history, system, the tool declarations about to be sent, and the overhead the server
    /// reported on the last call to this model).
    fn output_room(&self, model: &ModelSpec, tools: &[po_core::ToolSpec]) -> u32 {
        room_for(model, self.session.request_tokens(&model.id, session::tools_tokens(tools)))
    }

    pub fn last_call(&self) -> Option<CallStats> {
        self.last_call
    }

    /// Enables or disables delegation to subagents.
    pub fn set_delegation(&mut self, enabled: bool) {
        self.delegation_enabled = enabled;
    }

    pub fn delegation_enabled(&self) -> bool {
        self.delegation_enabled
    }

    /// Applies the session settings to a request.
    fn configure(&self, request: Completion) -> Completion {
        apply_settings(&self.settings, request)
    }

    /// Fits a request into the room the model's window genuinely has left after its prompt.
    fn fitted(&self, model: &ModelSpec, tools: &[po_core::ToolSpec], request: Completion) -> Completion {
        fit_request(model, self.output_room(model, tools), request)
    }

    /// Associates a provider with a model. Several models may share a provider.
    pub fn attach(&mut self, model_id: impl Into<String>, provider: Arc<dyn Provider>) {
        self.providers.insert(model_id.into(), provider);
    }

    pub fn router_mut(&mut self) -> &mut Router {
        &mut self.router
    }

    pub fn router(&self) -> &Router {
        &self.router
    }

    /// A full turn: the user's request, then as many tool round trips as the model asks for,
    /// until it hands control back.
    pub async fn turn(
        &mut self,
        input: &str,
        sink: &mut (impl FnMut(AgentEvent) + Send),
    ) -> Result<(), AgentError> {
        self.close_outside();
        // Whether subagents may run in the background depends on the server's slots: known
        // before the tools are offered.
        if let Some(model) = self.session_model() {
            self.learn_slots(&model, false).await;
        }
        // Auto mode weighs its choices again for each turn, with the figures of the turns before.
        self.auto_turn.clear();
        let mode = self.work_mode.get();
        if mode != self.announced_mode {
            self.pending_context.push(mode.note().to_owned());
            self.announced_mode = mode;
        }
        let rigor = self.rigor();
        if self.announced_rigor != Some(rigor) {
            self.pending_context.push(rigor.note().to_owned());
            self.announced_rigor = Some(rigor);
        }
        self.announce_state().await;
        // What this turn will change is measured against the tree as it is now: the user's own
        // uncommitted work is not reviewed as the model's.
        self.launched_plan = None;
        self.turn_snapshot = if rigor != review::Rigor::Direct && self.can_review() {
            let root = self.ctx.workspace.root().to_path_buf();
            tokio::task::spawn_blocking(move || review::snapshot(&root)).await.ok().flatten()
        } else {
            None
        };
        // Goals met: the next message is a new task. Goals not met yet stay: "continue" goes on
        // with them.
        if self.goals.as_ref().is_some_and(|g| g.verified) {
            self.goals = None;
            // The list met last turn leaves the terminal and the phone now, not at this turn's end.
            sink(AgentEvent::Goals(Vec::new()));
        }
        if let Some(goals) = self.goals.as_mut() {
            goals.rounds = 0;
        }
        // What the session can read: one model that sees is enough, the router will pick it
        // for a message carrying an image.
        let media = self.router.models().iter().fold(po_tools::Media::default(), |acc, m| {
            let own = media_of(&m.capabilities);
            po_tools::Media { image: acc.image || own.image, video: acc.video || own.video, audio: acc.audio || own.audio, watch_video: false }
        });
        // A video goes through `watch_video`, never into the conversation (watch.rs).
        let media = po_tools::Media { watch_video: media.video, ..media };
        self.ctx.media = media;
        let input = if self.pending_context.is_empty() {
            input.to_owned()
        } else {
            let mut joined = std::mem::take(&mut self.pending_context).join("\n\n");
            joined.push_str("\n\n");
            joined.push_str(input);
            joined
        };
        let (mut message, attachments) = mentions::build_user_message(&input, &self.ctx.workspace, media);
        // The state is Po's perception, not the user's text: put after the mentions are read, so
        // an `@file` inside a set-aside question attaches nothing.
        if let Some(state) = self.pending_state.take() {
            match message.content.iter_mut().find_map(|b| if let ContentBlock::Text { text } = b { Some(text) } else { None }) {
                Some(text) => *text = format!("{state}\n\n{text}"),
                None => message.content.insert(0, ContentBlock::text(state)),
            }
        }
        let mut images = Vec::new();
        for attachment in attachments {
            // A file sent from a phone is named as the user knows it: without its folder nor the
            // time the PC put before it.
            let shown = |path: String| match path.strip_prefix(".po/uploads/") {
                Some(file) => file.get(16..).filter(|_| file.as_bytes().get(15) == Some(&b'-')).unwrap_or(file).to_owned(),
                None => path,
            };
            if let mentions::Attachment::Image { path, kind: po_tools::media::Kind::Image, .. } = &attachment {
                images.push(self.ctx.workspace.root().join(path).display().to_string());
            }
            sink(AgentEvent::Notice(match attachment {
                mentions::Attachment::Text { path, lines, truncated: false } => {
                    po_i18n::t!("agent.attach.text", path = shown(path), lines = lines)
                }
                mentions::Attachment::Text { path, lines, truncated: true } => {
                    po_i18n::t!("agent.attach.text_truncated", path = shown(path), lines = lines)
                }
                mentions::Attachment::Image { path, bytes, kind } => {
                    po_i18n::t!("agent.attach.media", kind = kind.label(), path = shown(path), kb = bytes.div_ceil(1024))
                }
                mentions::Attachment::SkippedImage { path, kind } => {
                    po_i18n::t!("agent.attach.skipped", path = shown(path), kind = kind.label())
                }
                mentions::Attachment::Watched { path } => po_i18n::t!("agent.attach.watched", path = shown(path)),
            }));
        }
        for path in images {
            sink(AgentEvent::Image { path, generated: false });
        }
        // What a job that ended made (the message waking Po says): shown by Po itself.
        for path in mentions::job_results(&input).into_iter().filter(|p| std::path::Path::new(p).is_file()) {
            sink(AgentEvent::Image { path, generated: true });
        }
        self.session.push(message);
        self.paused = None;
        self.pause.store(false, Ordering::Relaxed);
        let state = TurnState {
            start: 0,
            usage: Usage::default(),
            cost_before: self.session.ledger.total_cost(),
            verification_round: 0,
            continuations: 0,
            loops: 0,
        };
        let result = self.run_loop(state, sink).await;
        self.last_turn_end = Some(std::time::Instant::now());
        // A turn paused is not over; one without a model never ran.
        if self.paused.is_none()
            && !matches!(result, Err(AgentError::NoModel(_) | AgentError::NoProvider(_)))
            && let Some(model) = &self.orchestrator
        {
            let role = pack::Role::of_turn(self.work_mode.get() == work_mode::WorkMode::Plan);
            reliability::record_run(&model.id, role, result.is_ok(), 0, 0);
        }
        result
    }

    /// The turn stopped at the interface's request, between two model calls: settings are
    /// waiting to be applied before continuing.
    pub fn is_paused(&self) -> bool {
        self.paused.is_some()
    }

    /// Clears any paused turn and paused subagents state.
    pub fn clear_paused(&mut self) {
        self.paused = None;
        self.paused_subagents.clear();
        self.pause.store(false, Ordering::Relaxed);
    }

    /// Flag the interface raises to request a pause at the next safe point: right after the
    /// tool results, before calling the model again.
    pub fn pause_handle(&self) -> Arc<AtomicBool> {
        self.pause.clone()
    }

    /// Set by the interface when the user sends a message during the turn, with the pause: a
    /// long call in progress then goes on in the background instead of holding the message.
    pub fn message_handle(&self) -> Arc<AtomicBool> {
        self.user_waiting.clone()
    }

    /// Resumes a paused turn, where it stopped: the subagents paused with it go on first, from
    /// their own conversations, and their results replace what stood for them.
    /// Closes the folder a stopped write call left open outside the workspace.
    fn close_outside(&mut self) {
        if let Some(dir) = self.outside_open.take() {
            self.ctx.workspace.forbid_write(&dir);
        }
    }

    pub async fn resume(&mut self, sink: &mut (impl FnMut(AgentEvent) + Send)) -> Result<(), AgentError> {
        self.close_outside();
        let Some(state) = self.paused.take() else {
            return Ok(());
        };
        self.pause.store(false, Ordering::Relaxed);
        let mut still = Vec::new();
        for paused in std::mem::take(&mut self.paused_subagents) {
            let outcome = match self.prepare_subagent(&paused.call_id, &paused.input, sink) {
                Ok((mut job, _)) => {
                    job.resume_from = Some(paused.messages.clone());
                    job.pause = Some(self.pause.clone());
                    if let Some(monitor) = &self.monitor {
                        let _ = monitor.send(SubagentUpdate::Started {
                            id: job.card.clone(),
                            agent: job.agent.clone(),
                            model: job.model.display_name.clone(),
                            task: paused.input.get("task").and_then(Value::as_str).unwrap_or("").to_owned(),
                            background: false,
                        });
                    }
                    let shared = self.ledger.clone().map(|l| l.take(&endpoint_key(&job.model)));
                    let result = run_subagent(job).await;
                    drop(shared);
                    for (usage, elapsed) in &result.calls {
                        self.session.record(&result.model.id, *usage, &result.model.pricing, *elapsed);
                    }
                    if let Some(messages) = result.paused {
                        still.push(PausedSubagent { messages, ..paused });
                        continue;
                    }
                    sink(AgentEvent::ToolFinished {
                        name: "task".into(),
                        summary: po_i18n::t!(
                            "agent.display.subagent_line",
                            agent = result.agent,
                            line = result.outcome.content.lines().next().unwrap_or_default()
                        ),
                        is_error: result.outcome.is_error,
                    });
                    result.outcome
                }
                Err(outcome) => outcome,
            };
            self.replace_result(&paused.call_id, outcome);
        }
        if !still.is_empty() {
            // Paused again before finishing: the turn stays paused.
            self.paused_subagents = still;
            self.paused = Some(state);
            return Ok(());
        }
        self.run_loop(state, sink).await
    }

    /// Puts the result of call `id` in place of what stood for it in the last tool results.
    fn replace_result(&mut self, id: &str, outcome: ToolOutcome) {
        for message in self.session.messages.iter_mut().rev() {
            for block in &mut message.content {
                if let ContentBlock::ToolResult { tool_use_id, content, is_error } = block
                    && tool_use_id == id
                {
                    *content = outcome.content;
                    *is_error = outcome.is_error;
                    return;
                }
            }
        }
    }

    /// The paused turn, to save with the session: its paused subagents (possibly none).
    /// `None` when no turn is paused.
    pub fn paused_turn(&self) -> Option<Vec<PausedSubagent>> {
        self.paused.as_ref().map(|_| self.paused_subagents.clone())
    }

    /// Restores a turn saved paused (a session resumed after a restart): it goes on at the next
    /// `resume`, from where it stopped. A subagent that went further before the process ended
    /// than the saved session says (its conversation is kept on disk at each step) resumes from
    /// there.
    pub fn restore_paused(&mut self, mut subagents: Vec<PausedSubagent>) {
        for paused in &mut subagents {
            if let Some(further) = self.progress.on_disk(&paused.call_id).filter(|m| m.len() > paused.messages.len()) {
                paused.messages = further;
            }
        }
        self.paused = Some(self.fresh_turn());
        self.paused_subagents = subagents;
    }

    /// Puts back the turn of a session just loaded: the one saved paused, with its subagents; or,
    /// saved without a pause, a turn the history shows cut short - it ends on the user's side
    /// (tool results the model never read, a message never answered: the process ended, the
    /// session was closed mid-turn). Such a turn goes on with `resume` (▶) or the next message,
    /// as a paused one does, rather than waiting for a "continue". A history ending on the
    /// model's answer has nothing to take up: no turn is kept.
    pub fn restore_turn(&mut self, paused: Option<Vec<PausedSubagent>>) {
        match paused {
            Some(subagents) => self.restore_paused(subagents),
            None if self.session.messages.last().is_some_and(|m| m.role == po_core::Role::User) => {
                self.paused_subagents.clear();
                self.paused = Some(self.fresh_turn());
            }
            None => self.clear_paused(),
        }
    }

    fn fresh_turn(&self) -> TurnState {
        TurnState { start: 0, usage: Usage::default(), cost_before: self.session.ledger.total_cost(), verification_round: 0, continuations: 0, loops: 0 }
    }

    /// Where the running subagents' conversations are kept, step by step (the session store's
    /// folder): an abrupt end of the process does not lose them.
    pub fn set_progress_dir(&mut self, dir: std::path::PathBuf) {
        self.progress.dir = Some(dir);
    }

    /// Saves the session at each safe point of a turn, through `save` (given the agent).
    pub fn set_checkpoint(&mut self, save: Checkpoint) {
        self.checkpoint = Some(save);
    }

    fn checkpoint(&self) {
        if let Some(save) = &self.checkpoint {
            save(self);
        }
    }

    /// The calls of the last answer still without results: their results as they stand (a
    /// subagent paused where it is, anything else not run), and the subagents to resume.
    fn pending(&self) -> Option<(Message, Vec<PausedSubagent>)> {
        let last = self.session.messages.last().filter(|m| m.role == po_core::Role::Assistant && m.has_tool_use())?;
        let mut blocks = Vec::new();
        let mut subagents = Vec::new();
        for (id, name, input) in last.tool_uses() {
            if name == "task" {
                let messages = self
                    .progress
                    .get(id)
                    .or_else(|| self.progress.on_disk(id))
                    .unwrap_or_else(|| vec![Message::user(input.get("task").and_then(Value::as_str).unwrap_or_default())]);
                subagents.push(PausedSubagent { call_id: id.to_owned(), input: input.clone(), messages });
                blocks.push(ContentBlock::tool_result(id, SUBAGENT_PAUSED));
            } else if input.get(po_core::tool::INVALID_ARGUMENTS).is_some() {
                // The call was never interrupted by the user: the output limit cut it in its
                // JSON. Saying "interrupted by the user" sent the model off re-explaining
                // itself at length instead of sending the call again, shorter.
                blocks.push(ContentBlock::tool_error(id, INVALID_ARGUMENTS_REPLY));
            } else {
                blocks.push(ContentBlock::tool_error(id, "[interrupted by the user before this call ran: run it again if it is still needed]"));
            }
        }
        Some((Message::tool_results(blocks), subagents))
    }

    /// The session as it should be saved now: whole (a turn cut between a call and its result
    /// is completed as an interruption would), and the turn's paused state if any - what a
    /// restart resumes from.
    pub fn saved_view(&self) -> (Vec<Message>, Option<Vec<PausedSubagent>>) {
        match self.pending() {
            Some((results, subagents)) => {
                let mut messages = self.session.messages.clone();
                messages.push(results);
                let mut all = self.paused_subagents.clone();
                all.extend(subagents);
                (messages, Some(all))
            }
            None => (self.session.messages.clone(), self.paused_turn()),
        }
    }

    /// After the user stopped a turn (its future dropped): keeps what it did. The calls under
    /// way get their results as they stand, the subagents keep their conversations, and the
    /// turn stays paused - `resume` (or a message) takes it up where it stopped.
    pub fn keep_after_interruption(&mut self, checkpoint: usize) -> Interrupted {
        self.friction(awareness::FrictionKind::Interrupted, "turn", "the user stopped a turn");
        self.last_turn_end = Some(std::time::Instant::now());
        self.pause.store(false, Ordering::Relaxed);
        if let Some((results, subagents)) = self.pending() {
            for paused in &subagents {
                self.progress.done(&paused.call_id);
            }
            self.session.push(results);
            self.paused_subagents.extend(subagents);
            self.paused = Some(self.fresh_turn());
            return Interrupted::Resumable;
        }
        let answered = self.session.messages.len() > checkpoint + 1;
        match self.session.messages.last().map(|m| m.role) {
            // Tool results are in: the model was about to go on.
            Some(po_core::Role::User) if answered => {
                self.paused = Some(self.fresh_turn());
                Interrupted::Resumable
            }
            Some(po_core::Role::Assistant) => Interrupted::Complete,
            _ => Interrupted::Nothing,
        }
    }

    async fn run_loop(
        &mut self,
        state: TurnState,
        sink: &mut (impl FnMut(AgentEvent) + Send),
    ) -> Result<(), AgentError> {
        self.hold_turn_slot();
        let result = self.run_steps(state, sink).await;
        self.turn_slot = None;
        result
    }

    async fn run_steps(
        &mut self,
        state: TurnState,
        sink: &mut (impl FnMut(AgentEvent) + Send),
    ) -> Result<(), AgentError> {
        let TurnState { start, usage: mut turn_usage, cost_before, mut verification_round, mut continuations, mut loops } = state;
        // The bound is a checkpoint, not a wall: at each one the turn goes on as long as it makes
        // progress (see `is_looping`). A task simply long - a build, a search through a code base -
        // finishes on its own terms; a turn going round in circles is stopped, and the user is told.
        let bound = self.max_steps.max(1);
        // Steps that called tools without a word to the user, and since when: past a few of them
        // the user is asked to be told where things stand (see `update_due`).
        let mut silent_steps = 0usize;
        let mut review_round = 0usize;
        let mut silent_since = std::time::Instant::now();
        // The calls of the last stretch, to tell progress from going round in circles.
        let mut recent_calls: std::collections::VecDeque<CallTrace> = std::collections::VecDeque::new();
        // Replies in a row without any call (see `MAX_BARE_REPLIES`).
        let mut bare_replies = 0usize;
        // The model wrote to the user since the last tools ran: a `done` without an answer then
        // hands back on those words.
        let mut said = false;
        // What it wrote since then: a `done` whose `answer` repeats it is not shown twice.
        let mut said_text = String::new();
        // Said once a turn: in a small window, every step shortens again.
        let mut shrunk_said = false;
        // A silent `done` was already sent back once this turn.
        let mut silent_done_seen = false;
        // The turn must never end in silence: `answered` turns true only when the model hands
        // back its own answer (or a clear accounting is given). Any other way out - an output
        // cut for good, a hand-back with nothing to say, a path not foreseen here - leaves it
        // false, and the loop's end gives the user a plain last word.
        let mut answered = false;
        for iteration in start.. {
            if iteration > start && (iteration - start) % bound == 0 {
                let done = iteration - start;
                // No cap on a turn that makes progress (a long build, a big refactor): it stops
                // only when its last calls go round in circles - the same calls bringing back the
                // same results, or nothing but failures.
                if is_looping(&recent_calls) {
                    self.friction(awareness::FrictionKind::LoopWarning, "going_in_circles", &format!("stopped after {done} round trips"));
                    sink(AgentEvent::LoopWarning {
                        message: po_i18n::t!("agent.notice.loop_limit", n = done).to_owned(),
                    });
                    answered = true; // the loop warning is the clear accounting
                    break;
                }
                loops += 1;
                sink(AgentEvent::LoopWarning { message: po_i18n::t!("agent.notice.loop_continues", n = done).to_owned() });
                // Goes on in the same message as the tool results it follows: two messages in a
                // row are refused by some formats, and the model must see the results and the
                // instruction together.
                self.push_turn_note(KEEP_GOING_PROMPT);
            }

            // Compact **before** choosing: the router rules out any model whose window cannot
            // absorb the prompt, so a history that has grown too long would leave no
            // candidate. The session would then fail on "no model available" instead of
            // shrinking - and stay blocked for good.
            // Sizing targets the actual destination model (pinned, orchestrator, or preferred local),
            // not an arbitrary large cloud window.
            let target_window = self.compaction_target_window();
            let prompt = self.prompt_for_routing();
            if target_window > 0 && prompt + RESERVE_TOKENS > target_window {
                self.compact_history(target_window, sink).await;

                let beyond_history = prompt.saturating_sub(self.session.estimated_prompt_tokens());
                if self
                    .session
                    .shrink_to(target_window.saturating_sub(RESERVE_TOKENS + beyond_history))
                    && !std::mem::replace(&mut shrunk_said, true)
                {
                    sink(AgentEvent::Notice(po_i18n::t!("agent.notice.messages_shrunk").to_owned()));
                }
            }

            // With a pack, the turn's role decides the model: planning in plan mode, building
            // otherwise - started first if a subagent's model took its place.
            if self.pack.is_some() {
                let role = pack::Role::of_turn(self.work_mode.get() == work_mode::WorkMode::Plan);
                if let Some(target) = self.pack_target(role, false, sink).await
                    && let Some(id) = self.pack_model(role, target, sink).await
                {
                    self.router.pin(Some(id));
                }
            }
            let (model, decision) = match self.pick(TaskClass::Orchestration) {
                Ok(res) => res,
                Err(AgentError::NoModel(_label)) if self.session.messages.len() > 1 => {
                    let fallback = if target_window > 0 { target_window } else { 8192 };
                    self.compact_history(fallback, sink).await;
                    self.session.shrink_to(fallback.saturating_sub(RESERVE_TOKENS));
                    self.pick(TaskClass::Orchestration)?
                }
                Err(err) => return Err(err),
            };
            self.orchestrator = Some(model.clone());

            if iteration == 0 || decision.reason.is_noteworthy() {
                sink(AgentEvent::ModelSelected {
                    model: model.display_name.clone(),
                    class: TaskClass::Orchestration,
                    reason: decision.reason.clone(),
                });
            }

            // Compaction is decided on the *whole* request, not on the history alone: the tool
            // declarations travel with every step, and the server's own figures correct what the
            // estimate cannot see (measured: a 292-message session counted 106,373 tokens while
            // the server had read 127,166 - the gap was the tools and the chat template, and the
            // answer had no room left).
            let tools = session::tools_tokens(&self.main_tools(&model));
            let prompt = self.session.request_tokens(&model.id, tools);
            if iteration > 0
                && let po_core::Origin::Local { endpoint, .. } = &model.origin
            {
                self.park_during_turn(endpoint).await;
            }
            sink(AgentEvent::Context {
                used: prompt,
                window: model.context_window,
                breakdown: self.session.context_breakdown(&model.id, tools),
            });

            // Warn before compacting: the user can then decide to split their work rather than
            // let the agent lose the start of the conversation.
            let budget = model.context_window.saturating_sub(RESERVE_TOKENS);
            if budget > 0
                && (prompt as f32) > (budget as f32 * COMPACTION_WARNING_RATIO)
                && prompt + RESERVE_TOKENS <= model.context_window
            {
                if !self.context_warning_emitted {
                    self.context_warning_emitted = true;
                    // Of the whole window, like the status bar: the budget before the summary
                    // leaves out the answer's reserve, and gave 85 % beside a bar at 45 %.
                    let pct = (prompt * 100 / model.context_window.max(1)).min(100);
                    sink(AgentEvent::ContextWarning {
                        pct,
                        left: budget.saturating_sub(prompt),
                        message: po_i18n::t!(
                            "agent.notice.context_warning",
                            pct = pct,
                            left = short_tokens(budget.saturating_sub(prompt))
                        ),
                    });
                }
            } else if budget > 0 && (prompt as f32) <= (budget as f32 * COMPACTION_WARNING_RATIO)
                && self.context_warning_emitted {
                    self.context_warning_emitted = false;
                    sink(AgentEvent::ContextWarningCleared);
                }

            // Compaction is decided on the *chosen* model's window: switching to a short-window
            // local model can make it necessary when it was not before.
            // Second pass: the chosen model may have a shorter window than the largest in the
            // fleet - which is the case when switching to a local model.
            if prompt + RESERVE_TOKENS > model.context_window {
                self.compact_history(model.context_window, sink).await;
                let beyond_history = prompt.saturating_sub(self.session.estimated_prompt_tokens());
                if self
                    .session
                    .shrink_to(model.context_window.saturating_sub(RESERVE_TOKENS + beyond_history))
                    && !std::mem::replace(&mut shrunk_said, true)
                {
                    sink(AgentEvent::Notice(po_i18n::t!("agent.notice.messages_shrunk").to_owned()));
                }
                self.context_warning_emitted = false;
                sink(AgentEvent::ContextWarningCleared);
            }

            // A local model costs nothing in money, but it costs compute time and VRAM.
            // Measuring only tokens would give the illusion that local is free, whereas that is
            // precisely the trade-off the user must be able to make.
            let started = std::time::Instant::now();
            let mut first_output: Option<std::time::Instant> = None;
            // The reply to the note asking for a call: its text is held until the reply is whole.
            // With a call, it is shown; without one it can only say again what the reply before
            // said (the note asks for `done` "without repeating") - a local model wrote its whole
            // report twice in a row (2026-12-10). The turn then ends on the first.
            let answering_note = self.session.messages.last().is_some_and(is_end_note);
            let mut response = {
                let mut observed = |event: AgentEvent| {
                    if first_output.is_none()
                        && matches!(event, AgentEvent::TextDelta(_) | AgentEvent::ThinkingDelta(_))
                    {
                        first_output = Some(std::time::Instant::now());
                    }
                    if answering_note && matches!(event, AgentEvent::TextDelta(_)) {
                        return;
                    }
                    sink(event)
                };
                self.call_resilient(&model, &mut observed).await?
            };
            // Empty, it is not a repeat: a call the server dropped (a wrong name) - asked again.
            let restated = answering_note && !response.message.has_tool_use() && !response.message.visible_text().trim().is_empty();
            let as_written = response.message.clone();
            if restated {
                response.message.content.retain(|b| !matches!(b, ContentBlock::Text { .. }));
            }
            let elapsed = started.elapsed().as_secs_f64();
            let stats = first_output.map(|first| {
                let ttft = first.duration_since(started).as_secs_f64();
                CallStats::measure(ttft, (elapsed - ttft).max(0.0), &response.usage)
            });
            // A local model's speed on this PC, learned answer after answer.
            if let Some(s) = stats
                && matches!(model.origin, po_core::Origin::Local { .. })
            {
                experience::record(&model.id, s.completion_tokens, s.generation_tok_s, response.usage.input_tokens, s.prefill_tok_s, s.ttft);
            }
            turn_usage += response.usage;
            self.session.record(&model.id, response.usage, &model.pricing, elapsed);

            for block in &response.message.content {
                match block {
                    ContentBlock::Thinking { text, .. } if !text.is_empty() => {
                        sink(AgentEvent::Thinking(text.clone()))
                    }
                    ContentBlock::Text { text } if !text.is_empty() && !is_call_debris(text) => {
                        sink(AgentEvent::Text(text.clone()))
                    }
                    _ => {}
                }
            }
            // After the text: the speed line must not stick to a response still being written
            // on screen.
            if let Some(stats) = stats {
                self.last_call = Some(stats);
                sink(AgentEvent::CallStats(stats));
            }

            let forced = std::mem::replace(&mut self.force_call, false);
            let explicit_end = self.ends_explicitly();
            let wants_tools = response.wants_tools();
            let cut = response.stop_reason == StopReason::MaxTokens;
            self.last_reply_cut = cut;
            // Not a snag of the model when the window left no more room for the answer: raising
            // the output limit could not help.
            let asked = self.settings.model_defaults.get(&model.id).and_then(|d| d.max_output_tokens).unwrap_or(model.max_output_tokens);
            if cut && room_for(&model, prompt).max(MIN_ANSWER_TOKENS) >= asked {
                self.friction(awareness::FrictionKind::OutputTruncated, "output_limit", "a reply was cut by the output limit");
            }
            let cut_text = cut && !restated && !response.message.has_tool_use();
            // The limit was reached *inside* a call: the call stands there, half written, its
            // arguments unreadable. It must still be answered - otherwise the turn ends on a call
            // with no result, the model is never told what happened, and it hands back after
            // thinking at length (observed: a whole window spent that way, the user typing
            // "continue" over and over). A call that came through complete is not a cut: it runs.
            let cut_call = cut
                && response
                    .message
                    .tool_uses()
                    .any(|(_, _, input)| input.get(po_core::tool::INVALID_ARGUMENTS).is_some());
            // `done` alone ends the turn: it is taken out of the history (the reply reads as the
            // answer it is, and the next turn's request has no call left without a result), its
            // `answer` shown as the reply's text.
            let mut done_alone = explicit_end && wants_tools && !cut_call && calls_done_alone(&response.message);
            // A `done` with not a word to the user since the last tools: asked once for the final
            // message (`run_tools` answers it), so the turn does not end in silence.
            let silent_done = done_alone && !said && response.message.visible_text().trim().is_empty() && without_done(&response.message).1.is_none();
            if silent_done && !std::mem::replace(&mut silent_done_seen, true) {
                done_alone = false;
            }
            let wants_tools = wants_tools && !done_alone;
            let mut final_text = response.message.visible_text();
            if is_call_debris(&final_text) {
                final_text.clear();
            }
            if done_alone {
                let (mut message, mut answer) = without_done(&response.message);
                let ended = {
                    let id = as_written.tool_uses().next().map(|(id, _, _)| id.to_owned()).unwrap_or_default();
                    Message::tool_results(result_blocks(&[ToolOutcome::ok(&id, "Turn ended.")]))
                };
                // Seen on Strata (2026-11-29): the reply written, then `done` carrying it again.
                let written = format!("{said_text}\n{final_text}");
                if answer.as_deref().is_some_and(|a| written.contains(a)) {
                    message.content.pop();
                    answer = None;
                }
                if let Some(answer) = answer {
                    sink(AgentEvent::Text(answer.clone()));
                    if !final_text.trim().is_empty() {
                        final_text.push_str("\n\n");
                    }
                    final_text.push_str(&answer);
                }
                if message.content.iter().any(|b| matches!(b, ContentBlock::Text { text } if !text.trim().is_empty())) {
                    message.content.push(ContentBlock::Exchange { messages: vec![as_written, ended] });
                    self.session.push(message);
                } else if self.session.messages.last().is_some_and(is_end_note) {
                    // A bare `done` answering the note: the turn ends on the words before it.
                    self.drop_note(vec![as_written, ended]);
                } else {
                    // Nothing to show for it: kept with its result, so the history stays whole.
                    self.session.push(as_written);
                    self.session.push(ended);
                }
            } else if restated {
                // The turn ends on the reply before the note: neither the note nor the repeat stays.
                self.drop_note(vec![as_written]);
            } else {
                self.session.push(response.message.clone());
            }

            if cut_text {
                if continuations >= MAX_CONTINUATIONS {
                    sink(AgentEvent::Notice(po_i18n::t!("agent.notice.output_cut_again").to_owned()));
                    break;
                }
                continuations += 1;
                sink(AgentEvent::Notice(po_i18n::t!(
                    "agent.notice.output_cut",
                    n = continuations,
                    max = MAX_CONTINUATIONS
                )));
                // A reply cut in its text is picked up where it stops: the model has nothing to
                // send again, only the rest to write.
                self.session.push(Message::user(CONTINUE_PROMPT));
                continue;
            }

            if cut_call {
                // The calls are answered either way: a call left without its result is refused by
                // most providers, and would make the next request fail.
                if continuations >= MAX_CONTINUATIONS {
                    sink(AgentEvent::Notice(po_i18n::t!("agent.notice.output_cut_again").to_owned()));
                    let outcomes = self.run_tools(&response.message, sink).await;
                    self.session.push(Message::tool_results(result_blocks(&outcomes)));
                    break;
                }
                continuations += 1;
                sink(AgentEvent::Notice(po_i18n::t!(
                    "agent.notice.output_cut",
                    n = continuations,
                    max = MAX_CONTINUATIONS
                )));
                // Goes on through the tools below: `run_tools` answers an unreadable call with the
                // reason, so the model sees *why* nothing ran and sends the call again, shorter.
            }

            // The model wants to hand control back while subagents are still working for it: we
            // wait for them, and it resumes with their results. Handing back control without
            // them would leave their work without a recipient.
            // The same for a call gone on in the background: the turn does not end before its
            // result, which the model may have to act on.
            if !wants_tools && !self.detached.is_empty() {
                sink(AgentEvent::Notice(po_i18n::t!("agent.notice.waiting_detached", n = self.detached.len())));
                let text = self.wait_detached(sink).await;
                self.session.push(Message::user(text));
                // A message of the user ended the wait: it goes in at this safe point.
                if self.pause.swap(false, Ordering::Relaxed) {
                    self.paused = Some(TurnState { start: iteration + 1, usage: turn_usage, cost_before, verification_round, continuations, loops });
                    return Ok(());
                }
                continue;
            }
            if !wants_tools && !self.background.is_empty() {
                sink(AgentEvent::Notice(match self.background.len() {
                    1 => po_i18n::t!("agent.notice.waiting_background_one").to_owned(),
                    n => po_i18n::t!("agent.notice.waiting_background", n = n),
                }));
                let text = self.collect_background(true, sink).await;
                self.session.push(Message::user(text));
                continue;
            }

            let has_text = !final_text.trim().is_empty();
            let has_tools = response.message.has_tool_use();
            said |= has_text;
            if has_text {
                said_text.push_str(&final_text);
                said_text.push('\n');
            }
            if has_text {
                silent_steps = 0;
                silent_since = std::time::Instant::now();
            } else if has_tools {
                silent_steps += 1;
            }
            // A step that came back whole ends the run of cuts: the bound is on cuts *in a row*.
            // Counted over the whole turn, two cuts an hour apart in a 300-step turn stopped it,
            // and the user had to type "continue" (observed 2026-11-10).
            if !cut && (has_tools || has_text) {
                continuations = 0;
            }
            if !explicit_end && !has_tools && !has_text && continuations < MAX_CONTINUATIONS {
                continuations += 1;
                self.session.push(Message::user(
                    "You generated internal thinking but emitted neither tool calls nor a response. Please execute the appropriate tool call or provide your answer directly now.",
                ));
                continue;
            }

            // No call, outside plan mode: the turn goes on, and the next request must call a tool -
            // the next step of the work, or `done`. Whatever the reply said ("je le corrige tout
            // de suite", a question, a report), the model decides by calling, not Po by reading.
            if wants_tools || done_alone || restated {
                bare_replies = 0;
            } else if explicit_end {
                bare_replies += 1;
                if bare_replies < MAX_BARE_REPLIES {
                    let tools = self.main_tools(&model);
                    self.session.push(Message::user(end_note(&tools, forced)));
                    self.force_call = true;
                    continue;
                }
                // The server let replies through without the call it was asked for: the turn is
                // handed back on what was said, and the user told why.
                self.friction(awareness::FrictionKind::OutputTruncated, "no_done", "replies without a call despite tool_choice");
                sink(AgentEvent::Notice(po_i18n::t!("agent.notice.no_done", n = bare_replies)));
            }

            if !wants_tools && self.work_mode.get().is_auto() && self.goals.as_ref().is_some_and(|g| !g.verified) {
                match self.verify_goals(sink).await {
                    GoalsOutcome::Met => {}
                    GoalsOutcome::Again(prompt) => {
                        self.session.push(Message::user(prompt));
                        continue;
                    }
                    GoalsOutcome::GiveUp => {
                        // The model did answer; the goals left unmet are already said (warning).
                        answered = said;
                        break;
                    }
                }
            }
            // Outside auto mode (builder, bypass): the goals are checked once, for display.
            if !wants_tools
                && matches!(self.work_mode.get(), WorkMode::Build | WorkMode::Bypass)
                && self.goals.as_ref().is_some_and(|g| !g.verified)
            {
                self.check_goals_for_display(sink).await;
            }

            // The changes of the turn read by an independent reviewer, before control is handed
            // back: the model fixes what is real, or says why a finding does not apply.
            if !wants_tools && let Some(prompt) = self.review_turn(&mut review_round, sink).await {
                self.session.push(Message::user(prompt));
                continue;
            }

            if !wants_tools {
                if self.settings.criteria.is_empty() {
                    // A genuine answer closes the turn silently; a hand-back with nothing to say
                    // still gets the last word below.
                    answered = said;
                    break;
                }
                // Acceptance criteria: control is only handed back once the model has gone
                // through an explicit verification, or after the allowed number of retries.
                if verification_round > 0 {
                    let (ok, failed) = count_verdicts(&final_text);
                    let total = self.settings.criteria.len();
                    if failed.is_empty() && ok >= total {
                        sink(AgentEvent::Notice(po_i18n::t!("agent.notice.criteria_ok", ok = ok, total = total)));
                        answered = true;
                        break;
                    }
                    if verification_round > MAX_VERIFICATION_ROUNDS {
                        sink(AgentEvent::Notice(po_i18n::t!(
                            "agent.notice.criteria_giveup",
                            ok = ok,
                            total = total,
                            max = MAX_VERIFICATION_ROUNDS,
                            failed = if failed.is_empty() { String::new() } else { format!(" ({})", failed.join(" ; ")) }
                        )));
                        answered = true; // the criteria verdict is the clear accounting
                        break;
                    }
                    sink(AgentEvent::Notice(po_i18n::t!(
                        "agent.notice.criteria_again",
                        ok = ok,
                        total = total,
                        round = verification_round,
                        max = MAX_VERIFICATION_ROUNDS
                    )));
                } else {
                    sink(AgentEvent::Notice(po_i18n::t!("agent.notice.criteria_checking").to_owned()));
                }
                verification_round += 1;
                self.session.push(Message::user(verification_prompt(&self.settings.criteria)));
                continue;
            }

            // The calls are known: a crash while they run (a long subagent) resumes them.
            self.checkpoint();
            let outcomes = self.run_tools(&response.message, sink).await;
            said = false;
            said_text.clear();
            // The turn's own calls count for its model; a subagent's are counted with it.
            let (mut turn_calls, mut turn_faults) = (0u64, 0u64);
            for (id, name, input) in response.message.tool_uses() {
                if let Some(outcome) = outcomes.iter().find(|o| o.tool_use_id == id) {
                    if name != "task" && name != orchestrate::TOOL {
                        turn_calls += 1;
                        turn_faults += u64::from(model_fault(name, outcome));
                    }
                    if outcome.is_error && is_ordinary_failure(name, &outcome.content) {
                        self.note_failure(name, &outcome.content);
                    }
                    recent_calls.push_back(CallTrace::of(name, input, outcome));
                    if recent_calls.len() > bound {
                        recent_calls.pop_front();
                    }
                }
            }
            reliability::record_calls(
                &model.id,
                pack::Role::of_turn(self.work_mode.get() == work_mode::WorkMode::Plan),
                turn_calls,
                turn_faults,
            );
            let mut blocks = result_blocks(&outcomes);
            // Background subagents that finished in the meantime hand in their result with the
            // tools': the model receives them as early as possible, without an extra message.
            if self.background.iter().any(|job| job.handle.is_finished()) {
                blocks.push(ContentBlock::text(self.collect_background(false, sink).await));
            }
            // Calls gone on in the background that ended meanwhile: handed in the same way.
            if self.detached.iter().any(|call| call.handle.is_finished()) {
                blocks.push(ContentBlock::text(self.collect_detached(false, sink).await));
            }
            // The phone coming or going, the context nearly full: told with the results, once.
            if let Some(note) = self.mid_turn_note(prompt, model.context_window) {
                blocks.push(ContentBlock::text(note));
            }
            // Joined to the results, at the end of the request: the cached prefix is untouched.
            if self.progress_updates && update_due(silent_steps, silent_since.elapsed()) {
                blocks.push(ContentBlock::text(UPDATE_REMINDER));
                silent_steps = 0;
                silent_since = std::time::Instant::now();
            }
            self.session.push(Message::tool_results(blocks));
            // A plan launched by the user: its implementation goes on in the same turn, from a
            // fresh context.
            if let Some(start) = self.plan_start.take() {
                self.begin_plan(start, sink);
                recent_calls.clear();
            }
            self.checkpoint();

            // Safe point: the history is complete (calls and results). Settings changed during
            // the turn apply here, before the model's next action.
            if self.pause.swap(false, Ordering::Relaxed) {
                self.paused = Some(TurnState {
                    start: iteration + 1,
                    usage: turn_usage,
                    cost_before,
                    verification_round,
                    continuations,
                    loops,
                });
                return Ok(());
            }
        }

        // Last resort: the loop ended some way other than the model's own answer (an output cut
        // for good, a silent hand-back, a case not foreseen above). Po tells the user plainly
        // rather than stop without a word.
        if !answered {
            sink(AgentEvent::Notice(po_i18n::t!("agent.notice.stopped_without_answer").to_owned()));
        }

        sink(AgentEvent::LoopWarningCleared);
        sink(AgentEvent::TurnCompleted {
            usage: turn_usage,
            cost: self.session.ledger.total_cost() - cost_before,
            local_share: self.session.ledger.local_share(),
            local_seconds: self.session.ledger.total_local_seconds(),
        });
        Ok(())
    }

    /// Runs a message's tool calls, in order, applying the permissions. Consecutive `task`
    /// calls go out together: their subagents run in parallel within the server's slots.
    async fn run_tools(
        &mut self,
        message: &Message,
        sink: &mut (impl FnMut(AgentEvent) + Send),
    ) -> Vec<ToolOutcome> {
        let calls: Vec<(String, String, Value)> = message
            .tool_uses()
            .map(|(id, name, input)| (id.to_owned(), name.to_owned(), input.clone()))
            .collect();

        let mut outcomes = Vec::new();
        let mut tasks: Vec<(String, Value)> = Vec::new();
        // Results of read-only calls run together ahead of their turn in the loop.
        let mut prefetched: HashMap<String, ToolOutcome> = HashMap::new();
        for (index, (id, name, input)) in calls.iter().cloned().enumerate() {
            // A run of calls that only read and need no approval: run together, in tasks of
            // their own, instead of one after the other - several files or pages for the time of
            // one. Only a run: a read after an edit in the same reply must see the edit.
            if !prefetched.contains_key(&id) && self.runs_freely(&name, &input) {
                let run: Vec<(String, String, Value)> =
                    calls[index..].iter().take_while(|(_, n, i)| self.runs_freely(n, i)).cloned().collect();
                if run.len() >= 2 {
                    let guards: Vec<(String, AbortOnDrop)> = run
                        .into_iter()
                        .map(|(call_id, call_name, call_input)| {
                            let (registry, ctx, task_id) = (self.registry.clone(), self.ctx.clone(), call_id.clone());
                            let handle = tokio::spawn(async move { registry.dispatch(&task_id, &call_name, call_input, &ctx).await });
                            (call_id, AbortOnDrop(Some(handle)))
                        })
                        .collect();
                    for (call_id, mut guard) in guards {
                        if let Some(handle) = guard.0.take() {
                            let outcome = handle.await.unwrap_or_else(|err| ToolOutcome::error(&call_id, format!("the call stopped: {err}")));
                            prefetched.insert(call_id, outcome);
                        }
                    }
                }
            }
            if input.get(po_core::tool::INVALID_ARGUMENTS).is_some() {
                // A call the output limit cut is counted as that, not twice.
                if !self.last_reply_cut {
                    self.friction(awareness::FrictionKind::InvalidArgs, name.as_str(), "arguments were not valid JSON");
                }
                sink(AgentEvent::ToolStarted { name: name.clone(), summary: String::new() });
                sink(AgentEvent::ToolFinished { name, summary: po_i18n::t!("agent.display.invalid_arguments").to_owned(), is_error: true });
                outcomes.push(ToolOutcome::error(&id, INVALID_ARGUMENTS_REPLY));
                continue;
            }
            if name == "question" {
                outcomes.push(self.ask_user(&id, &input, sink).await);
                continue;
            }
            // Alone, `done` reaches here only without a word to the user; with other calls, it waits.
            if name == DONE {
                outcomes.push(ToolOutcome::ok(&id, if calls.len() == 1 { DONE_NEEDS_WORDS } else { DONE_NOT_ALONE }));
                continue;
            }
            if name == watch::TOOL {
                sink(AgentEvent::ToolStarted { name: name.clone(), summary: summarize_call(&name, &input) });
                let outcome = self.watch_video(&id, &input).await;
                sink(AgentEvent::ToolFinished {
                    name,
                    summary: outcome.display.clone().unwrap_or_default(),
                    is_error: outcome.is_error,
                });
                outcomes.push(outcome);
                continue;
            }
            if name == RECALL {
                sink(AgentEvent::ToolStarted { name: name.clone(), summary: summarize_call(&name, &input) });
                let outcome = self.recall(&id, &input);
                sink(AgentEvent::ToolFinished {
                    name,
                    summary: outcome.display.clone().unwrap_or_default(),
                    is_error: outcome.is_error,
                });
                outcomes.push(outcome);
                continue;
            }
            if name == goals::TOOL {
                let outcome = self.goals_call(&id, &input, sink).await;
                outcomes.push(outcome);
                continue;
            }
            if name == plan::TOOL {
                let outcome = self.plan_call(&id, &input, sink).await;
                outcomes.push(outcome);
                continue;
            }
            // Auto mode: understanding comes before changing. Reading, searching and running
            // tests stay free; a change waits for the goals that will prove it.
            if self.work_mode.get().is_auto() && self.goals.is_none() && changes_something(&name, &input, self.ctx.workspace.root()) {
                sink(AgentEvent::ToolDenied { name: name.clone(), summary: po_i18n::t!("agent.goals.first").to_owned() });
                outcomes.push(ToolOutcome::error(&id, GOALS_FIRST));
                continue;
            }
            // Installing a change (Po Labs) comes after its goals are checked: what the user is
            // offered to try builds and passes, or the model reads why not.
            if name == APPLY && self.work_mode.get().is_auto() && self.goals.as_ref().is_some_and(|g| !g.verified) {
                match self.verify_goals(sink).await {
                    GoalsOutcome::Met => {}
                    GoalsOutcome::Again(prompt) => {
                        outcomes.push(ToolOutcome::error(&id, prompt));
                        continue;
                    }
                    GoalsOutcome::GiveUp => {
                        outcomes.push(ToolOutcome::error(&id, "the goals are still not met after the rounds allowed: tell the user what is missing instead of installing"));
                        continue;
                    }
                }
            }
            if name == orchestrate::TOOL {
                sink(AgentEvent::ToolStarted { name: name.clone(), summary: summarize_call(&name, &input) });
                let outcome = self.orchestrate_call(&id, &input, sink).await;
                sink(AgentEvent::ToolFinished { name, summary: outcome.display.clone().unwrap_or_default(), is_error: outcome.is_error });
                outcomes.push(outcome);
                continue;
            }
            if name == "task" {
                tasks.push((id, input));
                let next_is_task = calls.get(index + 1).is_some_and(|(_, n, _)| n == "task");
                if !next_is_task {
                    outcomes.extend(self.delegate(std::mem::take(&mut tasks), sink).await);
                }
                continue;
            }

            let Some(tool) = self.registry.get(&name) else {
                outcomes.push(
                    self.registry
                        .dispatch(&id, &name, input, &self.ctx)
                        .await,
                );
                continue;
            };

            let summary = summarize_call(&name, &input);
            if name == "bash" && rewrites_in_place(input.get("command").and_then(Value::as_str).unwrap_or("")) {
                sink(AgentEvent::ToolDenied { name: name.clone(), summary });
                outcomes.push(ToolOutcome::error(&id, IN_PLACE_REFUSED));
                continue;
            }
            if name == "bash"
                && let Some(path) = reaches_refused_file(
                    input.get("command").and_then(Value::as_str).unwrap_or(""),
                    &self.refused_files,
                    self.ctx.workspace.root(),
                )
            {
                sink(AgentEvent::ToolDenied { name: name.clone(), summary });
                outcomes.push(ToolOutcome::error(&id, format!("refused: this command reaches `{path}`, a file the workspace refused to a tool. {OUTSIDE_BOUNDARY}")));
                continue;
            }
            // A file written outside the workspace: the user decides, call by call, instead of a
            // refusal the model cannot get past (it could only ask them to do it by hand). The
            // folder opens for this call only. Asked even in bypass: the workspace is the
            // boundary that mode keeps; refused in plan mode, by the tool itself.
            if matches!(name.as_str(), "edit" | "write") && input.get("path").and_then(Value::as_str).is_some_and(is_network_path) {
                sink(AgentEvent::ToolDenied { name: name.clone(), summary });
                outcomes.push(ToolOutcome::error(&id, NETWORK_PATH_REFUSED));
                continue;
            }
            let mut input = input;
            let mut opened: Option<std::path::PathBuf> = None;
            if matches!(name.as_str(), "edit" | "write")
                && self.work_mode.get().gate() != Gate::Refuse
                && !self.pre_approved(&name, &input)
                && let Some((dir, target)) = outside_target(&self.ctx.workspace, &input)
            {
                let mut shown = input.clone();
                shown["path"] = Value::String(target.display().to_string());
                let label = po_i18n::t!("agent.display.outside_write", name = name);
                let granted = {
                    let approvals = self.approvals.clone();
                    let _turn = approvals.lock().await;
                    self.approver.approve(&label, &shown).await
                };
                if !granted {
                    self.friction(awareness::FrictionKind::OutsideWrite, name.as_str(), "the user refused a write outside the workspace");
                    sink(AgentEvent::ToolDenied { name: name.clone(), summary });
                    outcomes.push(ToolOutcome::error(&id, USER_REFUSED));
                    continue;
                }
                self.ctx.workspace.allow_write(&dir);
                // Remembered: a turn stopped during the call never reaches the line that closes
                // the folder; the next turn does.
                self.outside_open = Some(dir.clone());
                input = shown;
                opened = Some(dir);
            }
            // The user's hooks first: a rule they wrote holds whatever the model remembers.
            if let Err(reason) = po_tools::hooks::before_tool(self.ctx.workspace.root(), &name, &input) {
                sink(AgentEvent::ToolDenied { name: name.clone(), summary });
                outcomes.push(ToolOutcome::error(&id, format!("blocked by a hook of the user: {reason}")));
                continue;
            }
            // The user's lasting rules: a refusal wins over everything, an allowance spares the question.
            let ruled = po_tools::rules::decide(self.ctx.workspace.root(), &name, &input);
            let permission = match ruled {
                Some(Permission::Deny) => Permission::Deny,
                _ if opened.is_some() || self.pre_approved(&name, &input) => Permission::Allow,
                Some(ruled) => ruled,
                None => tool.permission(&input),
            };
            match permission {
                Permission::Deny => {
                    self.friction(awareness::FrictionKind::Denied, name.as_str(), "refused by the security policy");
                    sink(AgentEvent::ToolDenied { name: name.clone(), summary });
                    outcomes.push(ToolOutcome::error(&id, SECURITY_REFUSED));
                    continue;
                }
                Permission::Ask if self.work_mode.get().gate() == Gate::Refuse => {
                    let mut allowed_by_plan_gate = false;
                    if name == "bash" {
                        let cmd = input.get("command").and_then(Value::as_str).unwrap_or("");
                        if !po_tools::shell::is_statically_mutating(cmd) && self.verify_plan_read_command(cmd).await {
                            allowed_by_plan_gate = true;
                        }
                    }

                    if !allowed_by_plan_gate {
                        sink(AgentEvent::ToolDenied { name: name.clone(), summary: po_i18n::t!("agent.display.plan_mode", summary = summary) });
                        outcomes.push(ToolOutcome::error(
                            &id,
                            format!("{}: `{summary}` was not recognized as safe read-only; use safe inspection tools or propose the plan directly", work_mode::PLAN_REFUSAL),
                        ));
                        continue;
                    }
                }
                Permission::Ask => {
                    let approvals = self.approvals.clone();
                    let granted = (self.work_mode.get().gate() == Gate::Allow && !tool.always_ask(&input)) || {
                        let _turn = approvals.lock().await;
                        self.approver.approve(&name, &input).await
                    };
                    if !granted {
                        self.friction(awareness::FrictionKind::Denied, name.as_str(), "the user refused the call");
                        sink(AgentEvent::ToolDenied { name: name.clone(), summary });
                        // The refusal goes back to the model as a result: it must be able to
                        // propose something else rather than stay stuck.
                        outcomes.push(ToolOutcome::error(&id, USER_REFUSED));
                        continue;
                    }
                }
                Permission::Allow => {}
            }

            let summary_of_call = summary.clone();
            sink(AgentEvent::ToolStarted { name: name.clone(), summary });
            let edited = matches!(name.as_str(), "edit" | "write").then(|| input.get("path").and_then(Value::as_str).map(str::to_owned)).flatten();
            let read = (name == "read").then(|| input.get("path").and_then(Value::as_str).map(str::to_owned)).flatten();
            let mut outcome = if let Some(outcome) = prefetched.remove(&id) {
                outcome
            } else if detachable(&name) && opened.is_none() {
                match self.dispatch_detachable(&id, &name, &summary_of_call, input, sink).await {
                    Some(outcome) => outcome,
                    None => {
                        // Gone on in the background: the model reads the user's message now.
                        sink(AgentEvent::ToolFinished {
                            name,
                            summary: po_i18n::t!("agent.display.detached").to_owned(),
                            is_error: false,
                        });
                        let seconds = self.detached.last().map(|c| c.started.elapsed().as_secs()).unwrap_or(0);
                        outcomes.push(ToolOutcome::ok(&id, detached_result(seconds)));
                        continue;
                    }
                }
            } else {
                self.registry.dispatch(&id, &name, input, &self.ctx).await
            };
            if let Some(dir) = opened {
                self.ctx.workspace.forbid_write(&dir);
                self.outside_open = None;
            }
            if outcome.is_error
                && name != "bash"
                && let Some(file) = refused_path(&outcome.content).and_then(file_name_of)
            {
                if !self.refused_files.contains(&file) {
                    self.refused_files.push(file);
                }
                self.friction(awareness::FrictionKind::OutsideWrite, name.as_str(), "a path tool was refused a file outside the workspace");
                outcome.content.push_str(&format!("\n{OUTSIDE_BOUNDARY}"));
            }
            if let (Some(path), Some(goals)) = (&edited, &self.goals)
                && !outcome.is_error
                && let Some(note) = goals::edit_note(goals, self.ctx.workspace.root(), path)
            {
                outcome.content.push_str(&note);
            }
            sink(AgentEvent::ToolFinished { name, summary: finished_line(&outcome, &summary_of_call), is_error: outcome.is_error });
            sink(AgentEvent::ToolOutput { output: tool_output(&outcome) });
            if let Some(diff) = &outcome.diff {
                sink(AgentEvent::ToolDiff { diff: diff.clone() });
            }
            // An image the model looked at (a screenshot, a diagram), or a video (watched, or seen
            // through a sheet of its frames): the user sees it too.
            if let Some(path) = read
                && (outcome.shown || outcome.attachments.iter().any(|b| matches!(b, ContentBlock::Image { media_type, .. } if media_type.starts_with("image/") || media_type.starts_with("video/"))))
            {
                sink(AgentEvent::Image { path: self.ctx.workspace.root().join(path).display().to_string(), generated: false });
            }
            outcomes.push(outcome);
        }
        outcomes
    }

    /// A call that only reads and goes through without anyone asked: it may run beside others.
    fn runs_freely(&self, name: &str, input: &Value) -> bool {
        reads_only(name)
            && input.get(po_core::tool::INVALID_ARGUMENTS).is_none()
            && self.registry.get(name).is_some_and(|tool| matches!(tool.permission(input), Permission::Allow))
    }

    /// Runs a call that may take long, watching for a message of the user: past `DETACH_AFTER`
    /// with one waiting, the call goes on in the background and `None` comes back. The call runs
    /// in a task of its own either way, aborted if the turn stops while waiting for it.
    async fn dispatch_detachable(
        &mut self,
        id: &str,
        name: &str,
        summary: &str,
        input: Value,
        sink: &mut (impl FnMut(AgentEvent) + Send),
    ) -> Option<ToolOutcome> {
        // What the call prints goes to the screens as it comes, gathered every 100 ms.
        let (live, mut printed) = tokio::sync::mpsc::unbounded_channel::<String>();
        let ctx = ToolContext { live: Some(live), ..self.ctx.clone() };
        let (registry, call_id, call_name) = (self.registry.clone(), id.to_owned(), name.to_owned());
        let started = std::time::Instant::now();
        let mut guard = AbortOnDrop(Some(tokio::spawn(async move { registry.dispatch(&call_id, &call_name, input, &ctx).await })));
        let mut pending = String::new();
        // One clock for the whole call: a sleep made again at each turn of the loop would never
        // end while the call prints faster than it.
        let mut tick = tokio::time::interval(std::time::Duration::from_millis(100));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let handle = guard.0.as_mut()?;
            tokio::select! {
                joined = handle => {
                    guard.0 = None;
                    while let Ok(chunk) = printed.try_recv() {
                        pending.push_str(&chunk);
                    }
                    if !pending.is_empty() {
                        sink(AgentEvent::ToolLive { chunk: pending });
                    }
                    return Some(joined.unwrap_or_else(|err| ToolOutcome::error(id, format!("the call stopped: {err}"))));
                }
                Some(chunk) = printed.recv() => pending.push_str(&chunk),
                _ = tick.tick() => {
                    if !pending.is_empty() {
                        sink(AgentEvent::ToolLive { chunk: std::mem::take(&mut pending) });
                    }
                    if self.user_waiting.load(Ordering::Relaxed) && started.elapsed() >= DETACH_AFTER {
                        let handle = guard.0.take()?;
                        self.detached.push(DetachedCall { id: id.to_owned(), summary: summary.to_owned(), started, handle });
                        return None;
                    }
                }
            }
        }
    }

    /// Tools declared to the main agent. Subagents on the same server receive exactly the same
    /// list, to share the already cached prefix.
    fn main_tools(&self, model: &ModelSpec) -> Vec<ToolSpec> {
        let mut tools = self.registry.specs();
        if self.asker.is_some() {
            tools.push(question::tool_spec());
        }
        tools.push(goals::tool_spec());
        tools.push(plan::tool_spec());
        if self.ends_explicitly() {
            tools.push(done_tool_spec());
        }
        // Offered once something was compacted away: before, there is nothing to search.
        if !self.session.archive.is_empty() {
            tools.push(ToolSpec::new(
                RECALL,
                "Searches the part of this conversation that was compacted away, word for word: file contents read, \
                 command outputs, decisions. Use it when the summary lacks an exact detail, instead of redoing the work.",
                json!({
                    "type": "object",
                    "properties": {"query": {"type": "string", "description": "Words that must all appear, e.g. a function or file name"}},
                    "required": ["query"]
                }),
            ));
        }
        // Videos are watched in a context of their own (watch.rs), when a model of the session can.
        if self.ctx.media.watch_video {
            tools.push(watch::spec());
        }
        if self.delegation_enabled && !self.profiles.is_empty() {
            let parallel = self.parallel_limit(model);
            tools.push(task_tool_spec(&self.profiles, parallel, parallel >= 2));
            tools.push(orchestrate::spec());
        }
        tools
    }

    /// Does a turn end only through `done`? Everywhere but in plan mode, where the model only
    /// reads and writes a plan: a reply there is its answer.
    fn ends_explicitly(&self) -> bool {
        self.work_mode.get() != WorkMode::Plan
    }

    /// A `plan` call: the plan is saved; in plan mode, the user is asked to launch it.
    async fn plan_call(&mut self, id: &str, input: &Value, sink: &mut (impl FnMut(AgentEvent) + Send)) -> ToolOutcome {
        sink(AgentEvent::ToolStarted { name: plan::TOOL.to_owned(), summary: String::new() });
        let (title, body) = match plan::parse(input) {
            Ok(parsed) => parsed,
            Err(why) => {
                sink(AgentEvent::ToolFinished { name: plan::TOOL.to_owned(), summary: why.clone(), is_error: true });
                return ToolOutcome::error(id, why);
            }
        };
        let saved = plan::dir_for(self.ctx.workspace.root())
            .ok_or_else(|| "no data folder to save the plan in".to_owned())
            .and_then(|dir| plan::save(&dir, &title, &body).map_err(|e| e.to_string()));
        let path = match saved {
            Ok(path) => path,
            Err(why) => {
                sink(AgentEvent::ToolFinished { name: plan::TOOL.to_owned(), summary: why.clone(), is_error: true });
                return ToolOutcome::error(id, format!("the plan could not be saved: {why}"));
            }
        };
        let shown = path.display().to_string();
        sink(AgentEvent::ToolFinished {
            name: plan::TOOL.to_owned(),
            summary: po_i18n::t!("agent.plan.saved", title = title, path = shown).to_owned(),
            is_error: false,
        });
        if self.work_mode.get() != WorkMode::Plan {
            return ToolOutcome::ok(id, format!("Plan saved at {shown}. Implement it now, step by step."));
        }
        let Some(asker) = self.asker.clone() else {
            return ToolOutcome::ok(
                id,
                format!("Plan saved at {shown}. Nobody can launch it now (non-interactive session): end your turn with a short summary of the plan."),
            );
        };
        let question = question::Question {
            question: po_i18n::t!("agent.plan.ask", title = title).to_owned(),
            options: vec![
                question::QuestionOption {
                    label: po_i18n::t!("agent.plan.go_build").to_owned(),
                    description: po_i18n::t!("agent.plan.go_build_desc").to_owned(),
                    preview: None,
                },
                question::QuestionOption {
                    label: po_i18n::t!("agent.plan.go_bypass").to_owned(),
                    description: po_i18n::t!("agent.plan.go_bypass_desc").to_owned(),
                    preview: None,
                },
                question::QuestionOption {
                    label: po_i18n::t!("agent.plan.keep").to_owned(),
                    description: po_i18n::t!("agent.plan.keep_desc", path = shown).to_owned(),
                    preview: None,
                },
            ],
        };
        let answer = {
            let approvals = self.approvals.clone();
            let _turn = approvals.lock().await;
            asker.ask(&question).await
        };
        let (_, shown_answer) = question::outcome(&question, &answer);
        sink(AgentEvent::Asked { question: question.question.clone(), answer: shown_answer });
        match answer {
            Some(question::Answer::Choice(choice @ (0 | 1))) => {
                let mode = if choice == 0 { WorkMode::Build } else { WorkMode::Bypass };
                self.plan_start = Some(PlanStart { path, written: body, mode });
                ToolOutcome::ok(id, "The user launched the implementation: Po starts it now, in a fresh context.")
            }
            Some(question::Answer::Text(text) | question::Answer::Aside(text)) => ToolOutcome::ok(
                id,
                format!("The user did not launch the plan yet and said: \"{}\". Take it into account, then save the revised plan with this tool.", text.trim()),
            ),
            _ => ToolOutcome::ok(
                id,
                format!("The user keeps planning (they may edit {shown} themselves). End your turn with one short line and wait for their remarks."),
            ),
        }
    }

    /// Starts the implementation of a launched plan: the conversation is archived, the mode
    /// switched, and the model goes on from the plan and the user's request alone.
    fn begin_plan(&mut self, start: PlanStart, sink: &mut (impl FnMut(AgentEvent) + Send)) {
        let before = self.session.estimated_prompt_tokens();
        let requests = self.session.typed_requests(3);
        let plan = plan::read_back(&start.path, &start.written);
        self.launched_plan = Some(plan.clone());
        self.work_mode.set(start.mode);
        self.announced_mode = start.mode;
        self.goals = None;
        // A fresh context: the facts are told again, and the old conversation's questions are gone.
        self.announced_state.clear();
        self.deferred.clear();
        self.session.restart_from(Message::user(plan::implement_prompt(&start.path, &plan, &requests, start.mode.label())));
        // The parked cache was of the conversation before: it matches nothing anymore.
        if let (Some((_, parking)), Some(key)) = (&self.parking, &self.session_key) {
            parking.forget(key);
        }
        self.context_warning_emitted = false;
        let after = self.session.estimated_prompt_tokens();
        sink(AgentEvent::Notice(po_i18n::t!("agent.plan.started", mode = start.mode.label(), before = before, after = after).to_owned()));
    }

    /// The rigor turns follow: the one forced by the host, else the user's preference (`/rigor`).
    pub fn rigor(&self) -> review::Rigor {
        self.rigor_override.unwrap_or_else(review::Rigor::current)
    }

    /// Forces a rigor (`None`: back to the user's preference).
    pub fn set_rigor(&mut self, rigor: Option<review::Rigor>) {
        self.rigor_override = rigor;
    }

    /// Puts a profile (`/profile`) in the system prompt, in place of the previous one, or takes
    /// it out with `None`. It goes after the base prompt and adds to it: the way of working and
    /// writing stays the same, the profile gives the domain and its habits. Changing it makes
    /// the server read the conversation again once (the system prompt is its start).
    pub fn set_role(&mut self, role: Option<(&str, &str)>) {
        let system = &mut self.session.system;
        if let Some(start) = system.find(ROLE_START) {
            let end = system[start..].find(ROLE_END).map_or(system.len(), |e| start + e + ROLE_END.len());
            system.replace_range(start..end, "");
        }
        if let Some((name, text)) = role {
            system.push_str(&format!(
                "{ROLE_START}{name}\nThe user chose this profile for the session. It adds to everything above, \
                 which still applies; where it is more specific, follow it.\n\n{}{ROLE_END}",
                text.trim()
            ));
        }
        self.settings.role = role.map(|(name, _)| name.to_owned());
    }

    /// The profile in force, by name.
    pub fn role(&self) -> Option<&str> {
        self.settings.role.as_deref()
    }

    /// Whether a reviewer can be called: delegation on, and the `reviewer` profile known.
    fn can_review(&self) -> bool {
        self.delegation_enabled && self.profiles.iter().any(|p| p.name == "reviewer")
    }

    /// Reviews the turn's changes when the rigor asks for it; the findings to hand the model, or
    /// `None` when there is nothing to do (no change, too small, clean report, rounds used up).
    async fn review_turn(&mut self, round: &mut usize, sink: &mut (impl FnMut(AgentEvent) + Send)) -> Option<String> {
        let snapshot = self.turn_snapshot.clone()?;
        if !self.can_review() {
            return None;
        }
        let root = self.ctx.workspace.root().to_path_buf();
        let changes = tokio::task::spawn_blocking(move || review::changes(&root, &snapshot)).await.ok().flatten()?;
        let rounds = self.rigor().review_rounds(&changes, self.launched_plan.is_some());
        if *round >= rounds {
            return None;
        }
        *round += 1;
        sink(AgentEvent::Notice(
            po_i18n::t!("agent.review.start", files = changes.files.len(), lines = changes.lines).to_owned(),
        ));
        let task = review::task(&self.session.typed_requests(3), self.launched_plan.as_deref(), &changes);
        let id = format!("po-review-{round}");
        let outcomes = self.delegate(vec![(id, json!({"agent": "reviewer", "task": task}))], sink).await;
        let Some(outcome) = outcomes.into_iter().next().filter(|o| !o.is_error) else {
            sink(AgentEvent::Notice(po_i18n::t!("agent.review.failed").to_owned()));
            return None;
        };
        match review::findings_prompt(&outcome.content, *round, rounds) {
            None => {
                sink(AgentEvent::Notice(po_i18n::t!("agent.review.clean").to_owned()));
                None
            }
            Some(prompt) => {
                sink(AgentEvent::Notice(po_i18n::t!("agent.review.findings", round = *round, rounds = rounds).to_owned()));
                Some(prompt)
            }
        }
    }

    /// Puts the model's question to the user, one at a time, and returns their answer.
    async fn ask_user(&mut self, id: &str, input: &Value, sink: &mut (impl FnMut(AgentEvent) + Send)) -> ToolOutcome {
        let parsed = match question::parse(input) {
            Ok(q) => q,
            Err(err) => return ToolOutcome::error(id, err),
        };
        let answer = match self.asker.clone() {
            Some(asker) => {
                let approvals = self.approvals.clone();
                let _turn = approvals.lock().await;
                asker.ask(&parsed).await
            }
            None => None,
        };
        // Asking again is how the model picks a set-aside question back up.
        self.deferred.clear();
        if matches!(answer, Some(question::Answer::Aside(_) | question::Answer::Declined)) {
            let deferred = awareness::Deferred::new(parsed.question.clone());
            self.friction(awareness::FrictionKind::QuestionSetAside, "question", &deferred.question);
            self.deferred.push(deferred);
        }
        let (for_model, shown) = question::outcome(&parsed, &answer);
        sink(AgentEvent::Asked { question: parsed.question.clone(), answer: shown });
        ToolOutcome::ok(id, for_model)
    }

    /// Remembers a tool's failure: two of the same, close in time, are told to the model, and
    /// the journal of snags gets it.
    fn note_failure(&mut self, tool: &str, error: &str) {
        let signature = awareness::normalize_signature(error);
        self.friction(awareness::FrictionKind::ToolError, format!("{tool}|{signature}"), &format!("{tool}: {signature}"));
        self.failures.push(awareness::Failure { tool: tool.to_owned(), signature, turn: self.turn_no });
        if self.failures.len() > 64 {
            self.failures.remove(0);
        }
    }

    /// Background subagents running on a server.
    fn background_on(&self, endpoint: &str) -> usize {
        self.background.iter().filter(|job| job.endpoint == endpoint && !job.handle.is_finished()).count()
    }

    /// Can a subagent go to the background on this model? Only if a slot remains once the main
    /// agent - which will keep generating - and the background tasks already launched on this
    /// server are counted. Otherwise the main agent would wait anyway, in the server's queue,
    /// without knowing it.
    fn can_run_in_background(&self, model: &ModelSpec) -> bool {
        let endpoint = endpoint_key(model);
        if self.ledger.is_some() {
            // The ledger already counts this turn's slot.
            return self.held_on(&endpoint) < self.parallel_limit(model);
        }
        let main_here = self.session_model().is_some_and(|s| endpoint_key(&s) == endpoint);
        self.background_on(&endpoint) + usize::from(main_here) < self.parallel_limit(model)
    }

    /// A subagent's model: the user's setting, otherwise the profile's, otherwise the session's
    /// model. Also returns a note to display, if any.
    fn subagent_model(&mut self, profile: &Profile, prompt_tokens: u32) -> Result<(ModelSpec, Option<String>), String> {
        if let Some(model) = self.pack_subagent.as_ref().and_then(|id| self.router.get(id)).filter(|m| !self.router.is_disabled(&m.id)) {
            return Ok((model.clone(), None));
        }
        match self.model_choice(profile).as_str() {
            "session" => self
                .session_model()
                .map(|m| (m, None))
                .ok_or_else(|| "no model available for the session".to_owned()),
            "auto" => self
                .pick_for_subagent(profile.class(), prompt_tokens)
                .map(|(m, d)| {
                    let note = d.reason.is_noteworthy().then(|| d.reason.explain().to_owned());
                    (m, note)
                })
                .map_err(|e| e.to_string()),
            id => match self.router.get(id) {
                Some(model) if !self.router.is_disabled(id) => Ok((model.clone(), None)),
                _ => Err(format!(
                    "model \"{id}\" unavailable for subagent {} - see /modeles, or /agents modele {} session",
                    profile.name, profile.name
                )),
            },
        }
    }

    /// Prepares the job of a `task` call. Returns the job and whether it should go to the background.
    // The error is the result handed to the model, built at most once per call: boxing it would
    // only add noise.
    #[allow(clippy::result_large_err)]
    fn prepare_subagent(
        &mut self,
        id: &str,
        input: &Value,
        sink: &mut (impl FnMut(AgentEvent) + Send),
    ) -> Result<(SubagentJob, bool), ToolOutcome> {
        if !self.delegation_enabled {
            return Err(ToolOutcome::error(id, "a subagent cannot delegate in turn"));
        }
        let Some(task) = input.get("task").and_then(Value::as_str) else {
            return Err(ToolOutcome::error(id, "parameter \"task\" missing"));
        };
        let name = input
            .get("agent")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| input.get("class").and_then(Value::as_str).map(|c| legacy_role(c).to_owned()))
            .unwrap_or_else(|| "explorer".to_owned());
        let Some(profile) = self.profiles.iter().find(|p| p.name == name).cloned() else {
            let names: Vec<&str> = self.profiles.iter().map(|p| p.name.as_str()).collect();
            return Err(ToolOutcome::error(
                id,
                format!("unknown subagent \"{name}\" - available: {}", names.join(", ")),
            ));
        };

        // The subagent only receives its instruction and its own system prompt: that size is
        // what decides whether it fits in a small window, not the session's.
        let prompt_tokens = session::estimate_tokens(task) + SUBAGENT_SYSTEM_TOKENS;
        let (model, note) = self.subagent_model(&profile, prompt_tokens).map_err(|e| ToolOutcome::error(id, e))?;
        let model_capabilities = model.capabilities;
        let Some(provider) = self.providers.get(&model.id).cloned() else {
            return Err(ToolOutcome::error(id, format!("no provider for {}", model.id)));
        };
        if let Some(note) = note {
            sink(AgentEvent::Notice(po_i18n::t!(
                "agent.notice.subagent_model",
                agent = profile.name,
                model = model.display_name,
                note = note
            )));
        }
        let same_server = self.session_model().is_some_and(|s| endpoint_key(&s) == endpoint_key(&model));

        const READ_ONLY: [&str; 6] = ["read", "list", "glob", "grep", "web_search", "web_fetch"];
        let rules = format!(
            "You are the subagent \"{}\" of a development agent. You do not see its conversation: \
             only the task you received matters. Follow these rules to the letter:\n{}\n\n\
             Before each tool call, write a single short line starting with \"Progress:\" \
             that says where you stand (what you just learned, what you are doing now): the user \
             sees it live. Then return a concise, directly usable result, without preamble. \
             Answer in the language of the task.",
            profile.name,
            profile.rules.trim()
        );
        // On the session's server, the subagent reuses the main agent's system prompt and tools,
        // and receives its role in its first message. Measured on Strata (single slot): with a
        // prompt of its own, returning to the main conversation reread everything (0 tokens
        // reused); with the shared prefix, the subagent starts from the cache and the main
        // conversation resumes at least its system prompt and tools.
        let session_tools = self.session_model().map(|m| self.main_tools(&m)).unwrap_or_default();
        let (system, tools, allowed, task) = if same_server {
            let allowed = match profile.tools {
                ToolScope::Full => None,
                ToolScope::ReadOnly => Some(READ_ONLY.iter().map(|n| (*n).to_owned()).collect()),
            };
            let message = format!("[Subagent \"{}\"]\n{rules}\n\nTask:\n{task}", profile.name);
            (self.session.system.clone(), session_tools, allowed, message)
        } else {
            // Elsewhere, nothing to share: a short prompt and only the useful tools cost fewer
            // tokens every turn, which matters on a small model.
            let registry = match profile.tools {
                ToolScope::Full => self.registry.clone(),
                ToolScope::ReadOnly => self.registry.subset(&READ_ONLY),
            };
            let mut system = rules;
            if !self.subagent_preamble.is_empty() {
                system.push_str("\n\n");
                system.push_str(&self.subagent_preamble);
            }
            (system, registry.specs(), None, task.to_owned())
        };
        let wants_background = input.get("background").and_then(Value::as_bool).unwrap_or(false);
        let mut subagent_settings = self.settings.clone();
        if subagent_settings.reasoning_effort.is_none() {
            subagent_settings.reasoning_effort = self.session_model().and_then(|m| {
                self.settings.model_defaults.get(&m.id).and_then(|d| d.reasoning_effort.clone())
            });
        }
        if subagent_settings.temperature.is_none() {
            subagent_settings.temperature = self.session_model().and_then(|m| {
                self.settings.model_defaults.get(&m.id).and_then(|d| d.temperature)
            });
        }
        // Going on from a subagent that failed: its conversation, then what to do now.
        let resumed = input.get("resume").and_then(Value::as_str).map(str::trim).filter(|r| !r.is_empty());
        let card = self.subagent_cards.get(resumed.unwrap_or(id)).cloned().unwrap_or_else(|| resumed.unwrap_or(id).to_owned());
        self.subagent_cards.insert(id.to_owned(), card.clone());
        let resume_from = match resumed {
            Some(failed) => {
                let Some(mut messages) = self.progress.failed(failed) else {
                    return Err(ToolOutcome::error(id, format!("no failed subagent \"{failed}\" to go on from")));
                };
                messages.push(Message::user(format!(
                    "[Your previous run stopped before its end. Go on from where you were, without redoing what is done: {task}]"
                )));
                Some(messages)
            }
            None => None,
        };
        let job = SubagentJob {
            role: pack::Role::of_subagent(&profile.name, profile.class()),
            pause: None,
            resume_from,
            progress: self.progress.clone(),
            call_id: id.to_owned(),
            card,
            agent: profile.name.clone(),
            model,
            provider,
            registry: self.registry.clone(),
            ctx: ToolContext { media: media_of(&model_capabilities), ..self.ctx.clone() },
            approver: self.approver.clone(),
            approvals: self.approvals.clone(),
            work_mode: self.work_mode.clone(),
            settings: subagent_settings,
            system,
            tools,
            allowed,
            task,
            monitor: self.monitor.clone(),
        };
        Ok((job, wants_background))
    }

    /// A fixed orchestration (see [`orchestrate`]): the subagents run by Po itself, in parallel
    /// within each server's slots, one report back.
    async fn orchestrate_call(&mut self, id: &str, input: &Value, sink: &mut (impl FnMut(AgentEvent) + Send)) -> ToolOutcome {
        let pattern = input["pattern"].as_str().unwrap_or("").to_owned();
        let goal = input["goal"].as_str().unwrap_or("").trim().to_owned();
        if goal.is_empty() {
            return ToolOutcome::error(id, "give `goal`: what to review, solve or find, described completely");
        }
        let names: Vec<String> = self.profiles.iter().map(|p| p.name.clone()).collect();
        let pick = |wanted: &[&str]| wanted.iter().find(|w| names.iter().any(|n| n == *w)).map(|w| (*w).to_owned()).or_else(|| names.first().cloned());
        let Some(any) = pick(&[]) else { return ToolOutcome::error(id, "no subagent is available") };
        let angles = orchestrate::angles(input, &pattern);
        let failed = |outcomes: &[ToolOutcome]| outcomes.iter().filter(|o| o.is_error).count();
        let report = match pattern.as_str() {
            "review" => {
                let finder = pick(&["reviewer", "explorer"]).unwrap_or_else(|| any.clone());
                let verifier = pick(&["verifier", "reviewer"]).unwrap_or_else(|| any.clone());
                let calls = angles.iter().enumerate().map(|(i, a)| (format!("{id}-find{i}"), json!({"agent": finder, "task": orchestrate::finder_task(&goal, a)}))).collect();
                let found = self.delegate(calls, sink).await;
                let all: String = found.iter().filter(|o| !o.is_error).map(|o| o.content.as_str()).collect::<Vec<_>>().join("\n");
                let mut findings = orchestrate::tagged(&all, "FINDING");
                let unverified = findings.split_off(findings.len().min(orchestrate::MAX_VERIFIED));
                let calls = findings.iter().enumerate().map(|(i, f)| (format!("{id}-check{i}"), json!({"agent": verifier, "task": orchestrate::verifier_task(&goal, f)}))).collect();
                let verdicts = if findings.is_empty() { Vec::new() } else { self.delegate(calls, sink).await };
                let mut text = format!("Review of {} angle(s): {} finding(s), each handed to a verifier told to refute it.\n", angles.len(), findings.len() + unverified.len());
                let mut kept = 0;
                for (f, v) in findings.iter().zip(&verdicts) {
                    if !v.is_error && orchestrate::confirmed(&v.content) {
                        kept += 1;
                        let reason: String = v.content.lines().skip(1).collect::<Vec<_>>().join("\n").chars().take(900).collect();
                        text.push_str(&format!("\nCONFIRMED: {f}\n{}\n", reason.trim()));
                    }
                }
                text.push_str(&format!("\n{kept} confirmed, {} refuted.", findings.len() - kept - failed(&verdicts)));
                if failed(&found) + failed(&verdicts) > 0 {
                    text.push_str(&format!(" {} subagent(s) failed: their part is missing.", failed(&found) + failed(&verdicts)));
                }
                if !unverified.is_empty() {
                    text.push_str(&format!("\nNot verified ({} beyond the {} verified at most):\n- {}", unverified.len(), orchestrate::MAX_VERIFIED, unverified.join("\n- ")));
                }
                text
            }
            "compare" => {
                let solver = pick(&["planner", "explorer"]).unwrap_or_else(|| any.clone());
                let judge = pick(&["reviewer", "planner"]).unwrap_or_else(|| any.clone());
                let calls = angles.iter().enumerate().map(|(i, a)| (format!("{id}-try{i}"), json!({"agent": solver, "task": orchestrate::approach_task(&goal, a)}))).collect();
                let tries = self.delegate(calls, sink).await;
                let proposals: Vec<(String, String)> = angles.iter().zip(&tries).filter(|(_, o)| !o.is_error).map(|(a, o)| (a.clone(), o.content.clone())).collect();
                if proposals.is_empty() {
                    return ToolOutcome::error(id, "every approach failed: nothing to compare");
                }
                let verdict = self.delegate(vec![(format!("{id}-judge"), json!({"agent": judge, "task": orchestrate::judge_task(&goal, &proposals)}))], sink).await;
                let mut text = format!("{} approach(es) compared by a judge.\n\nJUDGE:\n{}\n", proposals.len(), verdict.first().map(|o| o.content.as_str()).unwrap_or("(the judge failed)"));
                for (i, (a, p)) in proposals.iter().enumerate() {
                    let short: String = p.chars().take(1500).collect();
                    text.push_str(&format!("\n--- Solution {} ({a}) ---\n{short}\n", i + 1));
                }
                text
            }
            "sweep" => {
                let searcher = pick(&["explorer", "reviewer"]).unwrap_or_else(|| any.clone());
                let mut found: Vec<String> = Vec::new();
                let mut rounds = 0;
                while rounds < orchestrate::MAX_ROUNDS {
                    rounds += 1;
                    let out = self.delegate(vec![(format!("{id}-round{rounds}"), json!({"agent": searcher, "task": orchestrate::sweep_task(&goal, &found)}))], sink).await;
                    let Some(report) = out.first().filter(|o| !o.is_error) else { break };
                    let new: Vec<String> = orchestrate::tagged(&report.content, "ITEM").into_iter().filter(|n| !found.iter().any(|f| f.eq_ignore_ascii_case(n))).collect();
                    if new.is_empty() {
                        break;
                    }
                    found.extend(new);
                }
                let mut text = format!("Sweep in {rounds} round(s) (until one found nothing new, {} at most): {} item(s).\n", orchestrate::MAX_ROUNDS, found.len());
                for f in &found {
                    text.push_str(&format!("- {f}\n"));
                }
                text
            }
            _ => return ToolOutcome::error(id, "pattern: review, compare or sweep"),
        };
        ToolOutcome::ok(id, report).with_display(po_i18n::t!("agent.display.orchestrated", pattern = pattern))
    }

    /// Hands tasks to subagents. Those that go to the background immediately return a launch
    /// acknowledgement; the others are awaited, in parallel within each server's slots.
    async fn delegate(
        &mut self,
        calls: Vec<(String, Value)>,
        sink: &mut (impl FnMut(AgentEvent) + Send),
    ) -> Vec<ToolOutcome> {
        let mut outcomes: Vec<Option<ToolOutcome>> = vec![None; calls.len()];
        let mut waited: Vec<(usize, SubagentJob)> = Vec::new();
        // The task a pack's model does that the user may have replayed by other models (one per
        // turn's batch of calls): its starting point is copied before it runs.
        let mut offered: Option<ReplayBase> = None;
        for (index, (id, input)) in calls.iter().enumerate() {
            // A pack's model for this subagent's role, started first. One that took the place of
            // the models loaded keeps the turn waiting for it: never in the background.
            let mut replaced = false;
            // The role and its model, when that is not the model doing the turn (nothing to switch otherwise).
            let mut role_of_call = None;
            if let Some(role) = self.pack_role_of_call(input)
                && let Some(target) = self.pack_target(role, true, sink).await
            {
                let turn = pack::Role::of_turn(self.work_mode.get() == work_mode::WorkMode::Plan);
                if self.pack_target(turn, false, sink).await.as_ref() != Some(&target) {
                    role_of_call = Some((role, target));
                }
            }
            // A task a pack's model does may be replayed by other models when nothing else writes
            // in the project meanwhile: the only call of its batch, nothing in the background - the
            // result kept then replaces this run's alone. The session waits for it.
            let replayable = role_of_call.is_some()
                && calls.len() == 1
                && self.replay_root.is_some()
                && self.asker.is_some()
                && self.background.is_empty()
                && self.detached.is_empty();
            if let Some((role, target)) = role_of_call.clone() {
                self.wait_out_engine_hold(&target, sink).await;
                replaced = match self.switcher.clone() {
                    Some(switcher) => switcher.how(&target).await == pack::SwitchHow::Replaced,
                    None => false,
                };
                self.pack_subagent = self.pack_model(role, target, sink).await;
            }
            let prepared = self.prepare_subagent(id, input, sink);
            self.pack_subagent = None;
            let (job, wants_background) = match prepared {
                Ok((job, background)) => (job, background && !replaced && !replayable),
                Err(outcome) => {
                    outcomes[index] = Some(outcome);
                    continue;
                }
            };
            // The instruction as the model wrote it, not the subagent's full message (which
            // starts with its rules): that is what the user wants to see go by.
            let task_line = input.get("task").and_then(Value::as_str).unwrap_or("").to_owned();
            // The slots as they are now, the server may have been restarted since.
            self.learn_slots(&job.model, true).await;
            if wants_background {
                if self.can_run_in_background(&job.model) {
                    let label = format!("t{}", self.next_background);
                    self.next_background += 1;
                    delegated(sink, &job, task_line, true);
                    if let Some(monitor) = &self.monitor {
                        let _ = monitor.send(SubagentUpdate::Started {
                            id: job.card.clone(),
                            agent: job.agent.clone(),
                            model: job.model.display_name.clone(),
                            task: input.get("task").and_then(Value::as_str).unwrap_or("").to_owned(),
                            background: true,
                        });
                    }
                    let agent = job.agent.clone();
                    let endpoint = endpoint_key(&job.model);
                    outcomes[index] = Some(ToolOutcome::ok(
                        id,
                        format!(
                            "Subagent {agent} started in the background ({label}). Continue your work: \
                             its result will be delivered to you as soon as it is ready."
                        ),
                    ).with_display(po_i18n::t!("agent.display.subagent_background", agent = agent, label = label)));
                    let slot = self.ledger.as_ref().map(|l| l.take(&endpoint));
                    let handle = tokio::spawn(async move {
                        let _slot = slot;
                        run_subagent(job).await
                    });
                    self.background.push(BackgroundJob { label, agent, endpoint, handle });
                    continue;
                }
                sink(AgentEvent::Notice(po_i18n::t!("agent.notice.no_free_slot", agent = job.agent)));
            }
            if replayable
                && let Some((role, target)) = role_of_call.clone()
            {
                offered = self.offer_replay(index, id, role, &target, sink).await;
            }
            delegated(sink, &job, task_line, false);
            if let Some(monitor) = &self.monitor {
                let _ = monitor.send(SubagentUpdate::Started {
                    id: job.card.clone(),
                    agent: job.agent.clone(),
                    model: job.model.display_name.clone(),
                    task: input.get("task").and_then(Value::as_str).unwrap_or("").to_owned(),
                    background: false,
                });
            }
            waited.push((index, job));
        }

        // One limit per server: the slots left by the background tasks running there. The main
        // agent waits for these results and occupies no slot in the meantime.
        let mut limits: HashMap<String, Arc<tokio::sync::Semaphore>> = HashMap::new();
        // Waiting, the turn holds no slot: its subagents may take it.
        let held_turn = !waited.is_empty() && self.turn_slot.take().is_some();
        for (_, job) in &waited {
            let endpoint = endpoint_key(&job.model);
            if limits.contains_key(&endpoint) {
                continue;
            }
            // Every slot taken by this session's own background subagents: these wait for one to
            // end rather than run beside them (on a server that has no slot for them, they would
            // only queue there, evicting each other's cache). Slots other sessions hold are given
            // back at their turn's end, not awaited here.
            let mut told = false;
            while self.parallel_limit(&job.model).saturating_sub(self.held_on(&endpoint)) == 0
                && self.background_on(&endpoint) > 0
            {
                if !told {
                    let running: Vec<String> = self
                        .background
                        .iter()
                        .filter(|b| b.endpoint == endpoint && !b.handle.is_finished())
                        .map(|b| format!("{} ({})", b.agent, b.label))
                        .collect();
                    sink(AgentEvent::Notice(po_i18n::t!(
                        "agent.notice.waits_for_background",
                        agent = job.agent,
                        running = running.join(", ")
                    )));
                    told = true;
                }
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
            let free = self.parallel_limit(&job.model).saturating_sub(self.held_on(&endpoint)).max(1);
            limits.insert(endpoint, Arc::new(tokio::sync::Semaphore::new(free)));
        }
        // Subagents that take every slot of the session's server - the only one of a single-slot
        // server - overwrite the conversation's cache: it goes to disk meanwhile and comes back
        // after, instead of being read again in full.
        let shared = self
            .orchestrator
            .as_ref()
            .map(endpoint_key)
            .filter(|e| waited.iter().any(|(_, job)| endpoint_key(&job.model) == *e));
        let parked = match &shared {
            Some(endpoint) => {
                let jobs = waited.iter().filter(|(_, job)| endpoint_key(&job.model) == *endpoint).count();
                self.park_main(endpoint, jobs).await
            }
            None => None,
        };
        let calls_by_index: Vec<(String, Value)> = calls.clone();
        let runs = waited.into_iter().map(|(index, mut job)| {
            job.pause = Some(self.pause.clone());
            let limit = limits[&endpoint_key(&job.model)].clone();
            let ledger = self.ledger.clone();
            async move {
                let _slot = limit.acquire_owned().await;
                let _shared = ledger.map(|l| l.take(&endpoint_key(&job.model)));
                (index, run_subagent(job).await)
            }
        });
        for (index, result) in futures_util::future::join_all(runs).await {
            for (usage, elapsed) in &result.calls {
                self.session.record(&result.model.id, *usage, &result.model.pricing, *elapsed);
            }
            // Offered for a replay: the user may have other models do it again, and keep one result.
            let result = match offered.take() {
                Some(base) if base.index == index && result.paused.is_none() => {
                    let (_, input) = calls_by_index[index].clone();
                    self.replay(base, result, &input, sink).await
                }
                other => {
                    offered = other;
                    result
                }
            };
            if let Some(messages) = result.paused {
                let (call_id, input) = calls_by_index[index].clone();
                self.paused_subagents.push(PausedSubagent { call_id, input, messages });
                outcomes[index] = Some(result.outcome);
                continue;
            }
            sink(AgentEvent::ToolFinished {
                name: "task".into(),
                summary: result.outcome.display.clone().unwrap_or_else(|| {
                    po_i18n::t!(
                        "agent.display.subagent_line",
                        agent = result.agent,
                        line = result.outcome.content.lines().next().unwrap_or_default()
                    )
                }),
                is_error: result.outcome.is_error,
            });
            sink(AgentEvent::ToolOutput { output: tool_output(&result.outcome) });
            outcomes[index] = Some(result.outcome);
        }
        self.unpark_main(parked).await;
        if held_turn {
            self.hold_turn_slot();
        }
        outcomes.into_iter().flatten().collect()
    }

    /// Collects the finished background subagents - or all of them, by waiting. Returns the
    /// text that hands their results to the model.
    async fn collect_background(&mut self, wait_all: bool, sink: &mut (impl FnMut(AgentEvent) + Send)) -> String {
        let (done, running): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.background).into_iter().partition(|job| wait_all || job.handle.is_finished());
        self.background = running;
        let mut text = String::new();
        for job in done {
            let result = match job.handle.await {
                Ok(result) => result,
                Err(err) => {
                    text.push_str(&format!("[Subagent {} ({}) interrupted: {err}]\n\n", job.agent, job.label));
                    continue;
                }
            };
            for (usage, elapsed) in &result.calls {
                self.session.record(&result.model.id, *usage, &result.model.pricing, *elapsed);
            }
            sink(AgentEvent::ToolFinished {
                name: "task".into(),
                summary: po_i18n::t!("agent.display.subagent_done", agent = result.agent, label = job.label),
                is_error: result.outcome.is_error,
            });
            text.push_str(&format!(
                "[Result of subagent {} started in the background ({}){}]\n{}\n\n",
                result.agent,
                job.label,
                if result.outcome.is_error { ", failed" } else { "" },
                result.outcome.content.trim()
            ));
        }
        text.trim_end().to_owned()
    }

    /// Stops the background subagents (conversation cleared, session closed). Returns their count.
    pub fn cancel_background(&mut self) -> usize {
        let count = self.background.len();
        for job in self.background.drain(..) {
            job.handle.abort();
        }
        // Calls gone on in the background stop with the turn: aborting drops their future, which
        // kills their process tree.
        for call in self.detached.drain(..) {
            call.handle.abort();
        }
        count
    }

    /// Waits for the calls gone on in the background, or for a message of the user, whichever
    /// comes first: the user is never kept waiting behind a long command. What finished is
    /// handed in, and what still runs is said.
    async fn wait_detached(&mut self, sink: &mut (impl FnMut(AgentEvent) + Send)) -> String {
        while !self.detached.iter().all(|call| call.handle.is_finished()) && !self.user_waiting.load(Ordering::Relaxed) {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let mut text = self.collect_detached(false, sink).await;
        if !self.detached.is_empty() {
            let still: Vec<String> = self.detached.iter().map(|c| format!("`{}` (id {})", c.summary, c.id)).collect();
            text.push_str(&format!(
                "

[Still running in the background: {}. The user sent you a message meanwhile: answer it; the results will come.]",
                still.join(", ")
            ));
        }
        text.trim().to_owned()
    }

    /// Results of the calls gone on in the background, all of them (`wait_all`) or those already
    /// finished, as one text for the model; empty when there is none.
    async fn collect_detached(&mut self, wait_all: bool, sink: &mut (impl FnMut(AgentEvent) + Send)) -> String {
        let (done, running): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.detached).into_iter().partition(|call| wait_all || call.handle.is_finished());
        self.detached = running;
        let mut text = String::new();
        for call in done {
            let seconds = call.started.elapsed().as_secs();
            let outcome = match call.handle.await {
                Ok(outcome) => outcome,
                Err(err) => ToolOutcome::error(&call.id, format!("the call stopped: {err}")),
            };
            sink(AgentEvent::Notice(po_i18n::t!("agent.notice.detached_done", call = call.summary, s = seconds)));
            sink(AgentEvent::ToolOutput { output: tool_output(&outcome) });
            text.push_str(&format!(
                "[Result of the call that went on in the background (id {}, `{}`), {} after {seconds} s:]\n{}\n\n",
                call.id,
                call.summary,
                if outcome.is_error { "failed" } else { "finished" },
                outcome.content
            ));
        }
        text.trim_end().to_owned()
    }

    /// Compaction requested by the user (`/compact`). Returns the estimated sizes before and
    /// after, and whether the summary comes from a model (otherwise, from truncation).
    pub async fn compact_now(&mut self, sink: &mut (impl FnMut(AgentEvent) + Send)) -> (u32, u32, bool) {
        let before = self.session.estimated_prompt_tokens();
        if self.session.messages.len() <= 6 {
            return (before, before, false);
        }
        let window = self.session_model().map_or(32_768, |m| m.context_window);
        let by_model = self.compact_history_with(window, sink, true).await;
        let after = self.session.estimated_prompt_tokens();
        if after >= before {
            return (before, before, by_model);
        }
        self.context_warning_emitted = false;
        (before, after, by_model)
    }

    /// Produces a summary of the history, preferably by entrusting it to a model.
    ///
    /// Truncating loses the start of the conversation without anyone knowing what disappeared.
    /// A summary keeps the decisions made and the files touched. This is typically a task of
    /// class `summarize`: the router will send it to the smallest sufficient model, often
    /// local - which makes compaction nearly free.
    ///
    /// The fallback to truncation is not a detail: compaction happens precisely when the
    /// context overflows, which is the worst moment to depend on a network call. A failure here
    /// must never interrupt the session.
    /// Compacts so that the conversation fits `window` again: the latest fifth of the window
    /// stays word for word, the rest becomes a summary - of that part only - and goes to the
    /// archive that `recall` searches. Returns whether a model wrote the summary.
    async fn compact_history(&mut self, window: u32, sink: &mut (impl FnMut(AgentEvent) + Send)) -> bool {
        self.compact_history_with(window, sink, false).await
    }

    /// [`Agent::compact_history`]; `only_if_smaller`: the history is kept as it was when its
    /// summary is not shorter than what it replaces - on a short history it can be longer
    /// (observed: 456 → 473 tokens), and compacting would then only lose the cache.
    async fn compact_history_with(
        &mut self,
        window: u32,
        sink: &mut (impl FnMut(AgentEvent) + Send),
        only_if_smaller: bool,
    ) -> bool {
        let cut = self.session.cut_for_budget(window / 5);
        if cut == 0 {
            return false;
        }
        let before = self.session.estimated_prompt_tokens();
        let mut live = CompactionLive::new(cut, session::estimate_messages("", &self.session.messages[..cut]), window);
        sink(AgentEvent::Compaction { stage: CompactionStage::Started, text: live.text() });
        let original = only_if_smaller.then(|| (self.session.messages.clone(), self.session.archive.len()));
        let (summary, by_model) = self.summarize_history(cut, &mut live, sink).await;
        if !by_model {
            live.model = None;
        }
        self.session.compact_at(summary, cut);
        let after = self.session.estimated_prompt_tokens();
        if let Some((messages, archived)) = original
            && after >= before
        {
            self.session.messages = messages;
            self.session.archive.truncate(archived);
            sink(AgentEvent::Compaction { stage: CompactionStage::Done, text: live.done(before, before) });
            return by_model;
        }
        sink(AgentEvent::Compaction { stage: CompactionStage::Done, text: live.done(before, after) });
        // What the model read about the session may be among what was summed up: told again.
        self.announced_state.clear();
        // The parked cache was of the history before: it matches nothing anymore.
        if let (Some((_, parking)), Some(key)) = (&self.parking, &self.session_key) {
            parking.forget(key);
        }
        by_model
    }

    /// Searches what compaction removed (the `recall` tool).
    /// A `watch_video` call: the video and the question go to a model that watches video, in a
    /// call of their own (no history, no tools); the conversation gets the answer's text only.
    async fn watch_video(&self, id: &str, input: &Value) -> ToolOutcome {
        let path = input.get("path").and_then(Value::as_str).unwrap_or("").trim();
        let question = input.get("question").and_then(Value::as_str).unwrap_or("").trim();
        if path.is_empty() || question.is_empty() {
            return ToolOutcome::error(id, "watch_video needs `path` (a video file) and `question`");
        }
        let Some((po_tools::media::Kind::Video, mime)) = po_tools::media::media_type(path) else {
            return ToolOutcome::error(id, format!("{path} is not a video file (mp4, webm, mov, mkv or avi)"));
        };
        if self.ctx.workspace.remote().is_some() {
            return ToolOutcome::error(id, "watch_video reads files of this computer: the workspace is on a remote machine");
        }
        let resolved = match self.ctx.workspace.resolve_for_read(path) {
            Ok(resolved) => resolved,
            Err(err) => return ToolOutcome::error(id, err.to_string()),
        };
        let bytes = match tokio::fs::read(&resolved).await {
            Ok(bytes) => bytes,
            Err(err) => return ToolOutcome::error(id, format!("{path}: {err}")),
        };
        let max = po_tools::media::Kind::Video.max_bytes();
        if bytes.len() > max {
            return ToolOutcome::error(id, format!("{path} weighs {} MiB - too large to send ({} MiB at most)", bytes.len() >> 20, max >> 20));
        }
        // The session's model when it watches video, otherwise the first one of the session that does.
        let model = self
            .session_model()
            .filter(|m| m.capabilities.video)
            .or_else(|| self.router.models().iter().find(|m| m.capabilities.video).cloned());
        let Some(model) = model else {
            return ToolOutcome::error(id, "no model of this session can watch video");
        };
        let Some(provider) = self.providers.get(&model.id).cloned() else {
            return ToolOutcome::error(id, format!("no provider for {}", model.id));
        };
        let message = watch::message(mime, po_tools::media::base64(&bytes), question);
        let request = apply_settings(&self.settings, Completion::new(model, watch::SYSTEM.to_owned(), vec![message]));
        match provider.complete(&request).await {
            Ok(response) => {
                let answer = response.message.visible_text();
                if answer.trim().is_empty() {
                    return ToolOutcome::error(id, format!("watching {path} gave an empty answer"));
                }
                ToolOutcome::ok(id, self.ctx.clamp(&watch::result_text(path, &answer)))
                    .with_display(po_i18n::t!("agent.display.watch_video", path = path))
            }
            Err(err) => ToolOutcome::error(id, format!("watching {path} failed: {err}")),
        }
    }

    fn recall(&self, id: &str, input: &Value) -> ToolOutcome {
        let query = input.get("query").and_then(Value::as_str).unwrap_or("").trim();
        if query.is_empty() {
            return ToolOutcome::error(id, "missing `query`");
        }
        let found = self.session.recall(query, 8);
        if found.is_empty() {
            return ToolOutcome::ok(id, format!("nothing in the archive contains all of: {query}"))
                .with_display(po_i18n::t!("agent.display.recall_none", query = query));
        }
        let count = found.len();
        ToolOutcome::ok(id, found.join("\n\n")).with_display(po_i18n::t!("agent.display.recall", query = query, n = count))
    }

    /// A request outside the conversation, shaped for the cache of a local server: the session's
    /// own prefix - system prompt, tools, the first `upto` messages, all already read by the
    /// server - then the instruction. A request with its own system prompt made a single-slot
    /// server drop the conversation, reread in full on the next turn.
    fn side_request(&self, model: &ModelSpec, instruction: &str, upto: usize) -> Completion {
        let mut messages = self.session.messages[..upto.min(self.session.messages.len())].to_vec();
        let instruction = format!(
            "[Harness request, outside the conversation: answer it directly, without any tool]\n{instruction}"
        );
        messages.push(Message::user(instruction.clone()));
        let tools = self.main_tools(model);
        // The same room rule applies here: this request is sent at the very moment the window is
        // full - which is why the summary was once left thinking for 24k tokens and never wrote it.
        fit_request(
            model,
            room_for(
                model,
                self.session.request_tokens(&model.id, session::tools_tokens(&tools))
                    + session::estimate_tokens(&instruction),
            ),
            apply_settings(
                &self.settings,
                Completion::new(model.clone(), self.session.system.clone(), messages).with_tools(tools),
            ),
        )
    }

    async fn summarize_history(
        &mut self,
        cut: usize,
        live: &mut CompactionLive,
        sink: &mut (impl FnMut(AgentEvent) + Send),
    ) -> (String, bool) {
        // On the session's local model, the summary is asked at the end of the conversation
        // itself: everything up to there is already in the server's cache, so the summary costs
        // no rereading - where sending the transcript apart meant reading it all again.
        if let Some(model) = self.session_model().filter(|m| m.origin.is_local())
            && let Some(provider) = self.providers.get(&model.id).cloned()
        {
            let request = self.side_request(&model, &format!("{SUMMARY_INSTRUCTION} Summarize the conversation above."), cut);
            let started = std::time::Instant::now();
            live.ask(&model, true);
            sink(AgentEvent::Compaction { stage: CompactionStage::Running, text: live.text() });
            if let Ok(response) = stream_followed(provider.as_ref(), &request, live, sink).await {
                self.session.record(&model.id, response.usage, &model.pricing, started.elapsed().as_secs_f64());
                let text = response.message.visible_text();
                if !text.trim().is_empty() {
                    live.learn();
                    return (text, true);
                }
            }
        }
        let transcript = session::transcript_of(&self.session.messages[..cut], 400);
        let fallback = summarize(&transcript);

        // We ask for a model able to absorb the history to summarize. If none exists - the
        // history exceeds every window - truncation is the only recourse, which is exactly
        // what the fallback does.
        let Ok((model, _)) = self.pick_for(
            TaskClass::Summarize,
            session::estimate_tokens(&transcript) + SUBAGENT_SYSTEM_TOKENS,
        ) else {
            return (fallback, false);
        };
        let Some(provider) = self.providers.get(&model.id).cloned() else {
            return (fallback, false);
        };

        // The session's thinking budget applies here too: without one, a local server let the
        // summary think for 24k tokens, at the very moment the window was full. The same room
        // rule applies: this request is sent precisely when there is no room left.
        let prompt = session::estimate_tokens(&transcript) + SUBAGENT_SYSTEM_TOKENS + self.session.prompt_overhead(&model.id);
        let request = fit_request(
            &model,
            room_for(&model, prompt),
            apply_settings(
                &self.settings,
                Completion::new(model.clone(), SUMMARY_INSTRUCTION.to_owned(), vec![Message::user(transcript)]),
            ),
        );

        let started = std::time::Instant::now();
        // Only a local model's time says something of this PC.
        if model.origin.is_local() {
            live.ask(&model, false);
        } else {
            live.model = Some(model.display_name.clone());
            live.asked = None;
        }
        live.thinking_chars.store(0, std::sync::atomic::Ordering::Relaxed);
        live.text_chars.store(0, std::sync::atomic::Ordering::Relaxed);
        sink(AgentEvent::Compaction { stage: CompactionStage::Running, text: live.text() });
        match stream_followed(provider.as_ref(), &request, live, sink).await {
            Ok(response) => {
                let text = response.message.visible_text();
                self.session.record(
                    &model.id,
                    response.usage,
                    &model.pricing,
                    started.elapsed().as_secs_f64(),
                );
                if text.trim().is_empty() {
                    (fallback, false)
                } else {
                    live.learn();
                    (text, true)
                }
            }
            Err(_) => (fallback, false),
        }
    }

    fn pick(&self, class: TaskClass) -> Result<(ModelSpec, po_router::Decision), AgentError> {
        // The size the router has to rule models out against is that of the *whole* request: a
        // model able to hold the history but not the tools that travel with it would answer with
        // a truncated reply.
        self.pick_for(class, self.prompt_for_routing())
    }

    /// Picks a subagent's model, avoiding the orchestrator's local server when possible: on a
    /// single-slot server, the subagent would wipe the conversation's cache there, and even
    /// with several slots it would compete for the GPU. Another server is taken if it reaches
    /// the task's floor; otherwise the same server remains allowed.
    /// Observed before this choice existed: in offline mode, a "search" subagent went to
    /// Strata, which was already orchestrating, while a model was running on the other card.
    fn pick_for_subagent(
        &mut self,
        class: TaskClass,
        prompt_tokens: u32,
    ) -> Result<(ModelSpec, po_router::Decision), AgentError> {
        let shared = match self.orchestrator.as_ref().map(|m| m.origin.clone()) {
            Some(po_core::Origin::Local { endpoint, .. }) => self
                .router
                .models()
                .iter()
                .filter(|m| matches!(&m.origin, po_core::Origin::Local { endpoint: e, .. } if *e == endpoint))
                .filter(|m| !self.router.is_disabled(&m.id))
                .map(|m| m.id.clone())
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        if shared.is_empty() {
            return self.pick_for(class, prompt_tokens);
        }
        for id in &shared {
            self.router.disable_model(id);
        }
        let elsewhere = self.pick_for(class, prompt_tokens);
        for id in &shared {
            self.router.enable_model(id);
        }
        // Deprived of the orchestrator, the router may relax the floor to avoid staying without
        // an answer (it does so in offline mode): such a choice is refused, and the task goes
        // back to the capable server.
        match elsewhere {
            Ok((model, decision)) if model.tier >= class.minimum_tier() => Ok((model, decision)),
            _ => self.pick_for(class, prompt_tokens),
        }
    }

    /// Picks a model for a given prompt size.
    ///
    /// The distinction matters for delegation: a subagent starts from a **fresh** context, not
    /// from the session's history. Applying the size of the ongoing conversation to it would
    /// rule out small-window models - precisely those the saving mode wants to use - for a
    /// context they will never have to process.
    fn pick_for(
        &self,
        class: TaskClass,
        prompt_tokens: u32,
    ) -> Result<(ModelSpec, po_router::Decision), AgentError> {
        let demand = Demand::new(class).with_prompt(prompt_tokens);
        let decision = self
            .router
            .select(&demand)
            .ok_or_else(|| AgentError::NoModel(class.label().to_owned()))?;
        let model = self
            .router
            .get(&decision.model_id)
            .cloned()
            .ok_or_else(|| AgentError::NoModel(class.label().to_owned()))?;
        Ok((model, decision))
    }

    /// Calls the model, absorbing failures.
    ///
    /// Three distinct behaviors, depending on the nature of the error:
    /// - **transient** (drop, 503, momentary quota): retry, with spacing;
    /// - **fatal for this model** (key rejected, unknown model, context exceeded): insisting
    ///   would be pointless, so the model is set aside and the router picks another;
    /// - **other**: the error is propagated.
    ///
    /// This is what makes a multi-source fleet useful in practice: a provider that goes down
    /// must not take the session down with it.
    async fn call_resilient(
        &mut self,
        model: &ModelSpec,
        sink: &mut (impl FnMut(AgentEvent) + Send),
    ) -> Result<po_core::CompletionResponse, AgentError> {
        let mut current = model.clone();
        // When a pause of the local engine began, as this call saw it, why, and whether the
        // model was told of its end.
        let mut held: Option<std::time::Instant> = None;
        let mut held_reason = String::new();
        let mut told_back = false;

        for _ in 0..MAX_MODEL_SWITCHES {
            let mut wait = RETRY_BACKOFF;

            let mut attempt = 0;
            while attempt < MAX_ATTEMPTS {
                attempt += 1;
                // Back from a pause: the model is told what happened meanwhile before its request
                // goes again - it was cut in the middle of its step and would go on as if no time
                // had passed (seen: "the pause is set, I keep watching", written after it).
                if !told_back && held.is_some() && self.hold_on(&current).is_none() {
                    told_back = true;
                    let since = held.map_or(std::time::Duration::ZERO, |at| at.elapsed());
                    let note = self.back_from_hold_note(&current, &held_reason, since);
                    self.push_turn_note(&note);
                }
                match self.call(&current, sink).await {
                    Ok(response) => {
                        if let Some(since) = held {
                            sink(AgentEvent::ModelBack { model: current.display_name.clone(), minutes: since.elapsed().as_secs().div_ceil(60) });
                        }
                        return Ok(response);
                    }
                    // Stopped on purpose by a script, which starts it again: no failure, no other
                    // model - the call waits, the turn and what runs in the background with it stay.
                    Err(AgentError::Provider(err)) if err.is_retryable() && self.hold_on(&current).is_some() => {
                        let reason = self.hold_on(&current).unwrap_or_default();
                        if held.is_none() {
                            held = Some(std::time::Instant::now());
                            held_reason = reason.clone();
                            sink(AgentEvent::ModelHeld { model: current.display_name.clone(), reason: reason.clone() });
                        }
                        self.wait_out_hold(&current).await;
                        attempt = 0;
                        wait = RETRY_BACKOFF;
                    }
                    Err(AgentError::Provider(err)) if err.is_context_overflow() => {
                        let window = current.context_window;
                        self.friction(awareness::FrictionKind::ContextOverflow, "server_refused", "the server refused a request as too long");
                        self.compact_history(window, sink).await;
                        let beyond = self.prompt_for_routing().saturating_sub(self.session.estimated_prompt_tokens());
                        self.session.shrink_to(window.saturating_sub(RESERVE_TOKENS + beyond));
                        continue;
                    }
                    Err(AgentError::Provider(err)) if err.is_retryable() && attempt < MAX_ATTEMPTS => {
                        sink(AgentEvent::Retrying {
                            model: current.display_name.clone(),
                            attempt,
                            error: err.to_string(),
                        });
                        tokio::time::sleep(wait).await;
                        wait *= 2;
                    }
                    Err(AgentError::Provider(err)) if err.is_fatal_for_model() => {
                        sink(AgentEvent::ModelDisabled {
                            model: current.display_name.clone(),
                            reason: err.to_string(),
                        });
                        self.router.disable_model(&current.id);
                        break;
                    }
                    Err(other) => return Err(other),
                }
            }

            // The current model is out of the game: ask the router again, which now ignores it.
            if !self.router.is_disabled(&current.id) {
                self.router.disable_model(&current.id);
            }
            match self.pick(TaskClass::Orchestration) {
                Ok((next, decision)) => {
                    sink(AgentEvent::ModelSelected {
                        model: next.display_name.clone(),
                        class: TaskClass::Orchestration,
                        reason: decision.reason.clone(),
                    });
                    current = next;
                }
                Err(_) => {
                    return Err(AgentError::NoModel(po_i18n::t!("agent.error.all_failed").to_owned()));
                }
            }
        }
        Err(AgentError::NoModel(po_i18n::t!("agent.error.too_many_switches").to_owned()))
    }

    /// Why a script stopped the local engine of `model` on purpose, while it is paused.
    fn hold_on(&self, model: &ModelSpec) -> Option<String> {
        let po_core::Origin::Local { endpoint, .. } = &model.origin else { return None };
        self.senses.as_ref()?.model_hold(endpoint)
    }

    /// Why a script stopped the local engine on purpose, regardless of port.
    fn engine_hold(&self) -> Option<String> {
        self.senses.as_ref()?.engine_hold()
    }

    /// Waits while a script pauses the local engine (`po hold`), so pack switching never loads a
    /// model behind its back.
    async fn wait_out_engine_hold(&mut self, label: &str, sink: &mut (impl FnMut(AgentEvent) + Send)) {
        let Some(reason) = self.engine_hold() else { return };
        let began = std::time::Instant::now();
        sink(AgentEvent::ModelHeld { model: label.to_owned(), reason: reason.clone() });
        while self.engine_hold().is_some() {
            tokio::time::sleep(HOLD_POLL).await;
        }
        let elapsed = began.elapsed();
        let note = self.back_from_hold_label_note(label, &reason, elapsed);
        self.push_turn_note(&note);
        sink(AgentEvent::ModelBack { model: label.to_owned(), minutes: elapsed.as_secs().div_ceil(60) });
    }

    /// What the model reads when its engine comes back from a pause a script put on it: how long
    /// it lasted, why, the jobs of this project that started or ended meanwhile, and that what it
    /// knew before may be outdated.
    fn back_from_hold_note(&self, model: &ModelSpec, reason: &str, lasted: std::time::Duration) -> String {
        self.back_from_hold_label_note(&model.display_name, reason, lasted)
    }

    fn back_from_hold_label_note(&self, label: &str, reason: &str, lasted: std::time::Duration) -> String {
        let minutes = lasted.as_secs().div_ceil(60);
        let began = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs().saturating_sub(lasted.as_secs());
        let root = self.ctx.workspace.root().display().to_string();
        let jobs: Vec<String> = po_tools::jobs::list()
            .into_iter()
            .filter(|(job, _)| same_dir(&job.cwd, &root) && (job.started >= began || job.ended.is_some_and(|e| e >= began)))
            .map(|(job, state)| {
                let how = match state {
                    po_tools::jobs::State::Running => "still running".to_owned(),
                    po_tools::jobs::State::Ended(Some(code)) => format!("ended, code {code}"),
                    po_tools::jobs::State::Ended(None) => "ended".to_owned(),
                    po_tools::jobs::State::Stopped => "stopped".to_owned(),
                };
                format!("job {} ({}): {how}", job.id, job.label)
            })
            .collect();
        let jobs = if jobs.is_empty() { String::new() } else { format!(" Meanwhile: {}.", jobs.join("; ")) };
        format!(
            "[Po: your request was cut: the local engine of {} was stopped by a script ({reason}) for about {minutes} min, \
             and is back now.{jobs} What you knew before the pause may be outdated - check where things stand (the jobs' \
             output, the files they wrote) before going on, rather than resuming as if no time had passed.]",
            label
        )
    }

    /// Waits while the engine of `model` is paused, looking every few seconds; after a while it
    /// returns anyway, so that an engine started again without the pause being lifted is tried.
    async fn wait_out_hold(&self, model: &ModelSpec) {
        let start = std::time::Instant::now();
        while start.elapsed() < HOLD_RETRY_EVERY {
            tokio::time::sleep(HOLD_POLL).await;
            if self.hold_on(model).is_none() {
                return;
            }
        }
    }

    /// Takes the note that ends the history out of it: the turn ends on the reply before it, which
    /// keeps the exact exchange (the note, then `answer`) for a local server's cache.
    fn drop_note(&mut self, answer: Vec<Message>) {
        let Some(note) = self.session.messages.pop() else { return };
        if let Some(reply) = self.session.messages.last_mut().filter(|m| m.role == po_core::Role::Assistant) {
            // Several notes in a row: the reply already carries what came before.
            let before = reply.content.iter().position(|b| matches!(b, ContentBlock::Exchange { .. })).map(|at| reply.content.remove(at));
            let mut messages = match before {
                Some(ContentBlock::Exchange { messages }) => messages,
                _ => vec![reply.clone()],
            };
            messages.push(note);
            messages.extend(answer);
            reply.content.push(ContentBlock::Exchange { messages });
        }
    }

    async fn call(
        &mut self,
        model: &ModelSpec,
        sink: &mut (impl FnMut(AgentEvent) + Send),
    ) -> Result<po_core::CompletionResponse, AgentError> {
        if model.origin.is_local() {
            self.slot_back().await;
        }
        let provider = self
            .providers
            .get(&model.id)
            .ok_or_else(|| AgentError::NoProvider(model.id.clone()))?;

        let tools = self.main_tools(model);
        // The raw count: the gap the server reports is measured against it (see `note_prompt_size`).
        let counted = self.session.counted_tokens(session::tools_tokens(&tools));
        let request = self.fitted(
            model,
            &tools,
            self.configure(
                Completion::new(model.clone(), self.session.system.clone(), self.session.messages.clone())
                    .with_tools(tools.clone()),
            ),
        );
        let mut request = request;
        request.require_tool = self.force_call;

        if !provider.supports_streaming() {
            let response = provider.complete(&request).await?;
            self.note_measured_prompt(model, &response.usage, counted);
            return Ok(response);
        }

        // Fragments are handed to the interface as they arrive: accumulating them to deliver
        // them in one block at the end would defeat the whole point of streaming. The markup of
        // a call written as text is held back: once read, it is a call, not words.
        let mut markup = CallMarkupFilter::default();
        let response = provider
            .stream(&request, &mut |delta| {
                match delta {
                    po_provider::Delta::Text(text) => {
                        let shown = markup.push(&text);
                        if !shown.is_empty() {
                            sink(AgentEvent::TextDelta(shown));
                        }
                    }
                    po_provider::Delta::Queued => sink(AgentEvent::Queued),
                    po_provider::Delta::Thinking(text) => {
                        sink(AgentEvent::ThinkingDelta(text.chars().count()));
                        sink(AgentEvent::ThinkingText(text));
                    }
                    _ => {}
                }
            })
            .await?;
        self.note_measured_prompt(model, &response.usage, counted);
        Ok(response)
    }

    /// Keeps what the server reported reading, against what Po counted for the same request.
    /// The gap is the model's chat template and how it renders the tool declarations: without it,
    /// a session believes it has room it does not have, and the reply is cut inside a call.
    fn note_measured_prompt(&mut self, model: &ModelSpec, usage: &po_core::Usage, counted: u32) {
        let measured = usage.prompt_total();
        if measured > 0 {
            self.session.note_prompt_size(&model.id, measured.min(u32::MAX as u64) as u32, counted);
        }
    }
}

/// Summary of a tool call, displayed before execution. What the user reads to decide.
/// What a finished call's line says: the tool's own words, else its result's first line - unless
/// that result is data (JSON, a list), whose first line is a lone `{` or `[`: the call's own
/// summary then stays (the phone showed "studio {" for a Studio query).
fn finished_line(outcome: &ToolOutcome, call: &str) -> String {
    if let Some(display) = &outcome.display {
        return display.clone();
    }
    let first = outcome.content.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    if !outcome.is_error && first.chars().all(|c| !c.is_alphanumeric()) && !call.is_empty() {
        return call.to_owned();
    }
    first.to_owned()
}

pub fn summarize_call(name: &str, input: &Value) -> String {
    match name {
        "bash" => first_line(input.get("command").and_then(Value::as_str).unwrap_or("")),
        "read" | "write" | "edit" | "list" => {
            input.get("path").and_then(Value::as_str).unwrap_or("").to_owned()
        }
        "glob" | "grep" => input.get("pattern").and_then(Value::as_str).unwrap_or("").to_owned(),
        watch::TOOL => format!(
            "{} - {}",
            input.get("path").and_then(Value::as_str).unwrap_or(""),
            first_line(input.get("question").and_then(Value::as_str).unwrap_or(""))
        ),
        "web_search" => input.get("query").and_then(Value::as_str).unwrap_or("").to_owned(),
        "web_fetch" => {
            let url = input.get("url").and_then(Value::as_str).unwrap_or("");
            match input.get("focus").and_then(Value::as_str).filter(|f| !f.trim().is_empty()) {
                Some(focus) => format!("{url} ({focus})"),
                None => url.to_owned(),
            }
        }
        "po_labs" => input.get("summary").or_else(|| input.get("resume")).and_then(Value::as_str).unwrap_or("").to_owned(),
        _ => plain_values(input),
    }
}

/// A call no summary is written for, read at a glance: its plain values ("node_info · QwenImage"),
/// not its JSON; the JSON when it has none.
fn plain_values(input: &Value) -> String {
    let Some(fields) = input.as_object() else { return input.to_string() };
    let values: Vec<String> = fields
        .values()
        .filter_map(|v| match v {
            Value::String(text) => Some(first_line(text)).filter(|t| !t.trim().is_empty()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .collect();
    if values.is_empty() {
        return input.to_string();
    }
    let joined = values.join(" · ");
    if joined.chars().count() > 120 { joined.chars().take(119).collect::<String>() + "…" } else { joined }
}

/// A token count read at a glance: "9,9k" rather than "9882".
/// A duration as said in a line: "45 s", "3 min", "1 h 05".
fn short_duration(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs} s"),
        60..3600 => format!("{} min", secs.div_ceil(60)),
        _ => format!("{} h {:02}", secs / 3600, (secs % 3600) / 60),
    }
}

fn short_tokens(n: u32) -> String {
    if n < 1000 {
        return n.to_string();
    }
    let text = format!("{:.1}k", f64::from(n) / 1000.0).replace(".0k", "k");
    if po_i18n::lang() == po_i18n::Lang::Fr { text.replace('.', ",") } else { text }
}

/// The first line of a multi-line text (a command with a heredoc), with "…" when there is more: a
/// call is shown on one line, and a 50-line script once counted as 50 calls on screen.
pub fn first_line(text: &str) -> String {
    let mut lines = text.lines().map(str::trim_end).filter(|l| !l.trim().is_empty());
    let first = lines.next().unwrap_or("").to_owned();
    if lines.next().is_some() { format!("{first} …") } else { first }
}

/// Fallback summary for compaction: the latest exchanges, truncated.
///
/// Having a model produce this summary would be better, but it would fail precisely when it is
/// needed most - when the context overflows. We therefore keep a fallback that calls nothing.
fn summarize(transcript: &str) -> String {
    const MAX: usize = 2000;
    if transcript.len() <= MAX {
        return transcript.to_owned();
    }
    let start = transcript.len() - MAX;
    let start = transcript
        .char_indices()
        .find(|(index, _)| *index >= start)
        .map(|(index, _)| index)
        .unwrap_or(0);
    format!("[start truncated]\n{}", &transcript[start..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thinking_budget_follows_the_level_and_the_window() {
        let mut settings = SessionSettings::default();
        assert_eq!(settings.thinking_budget(131_072), Some(8192), "Strata's window, no level chosen");
        assert_eq!(settings.thinking_budget(32_768), Some(2048));
        settings.reasoning_effort = Some("high".into());
        assert_eq!(settings.thinking_budget(131_072), Some(16_384));
        assert_eq!(settings.thinking_budget(32_768), Some(4096), "never more than an eighth of the window");
        settings.reasoning_effort = Some("none".into());
        assert_eq!(settings.thinking_budget(131_072), None);
        settings.thinking_budget = Some(3000);
        assert_eq!(settings.thinking_budget(131_072), Some(3000), "an explicit budget wins");
        settings.thinking_budget = Some(0);
        assert_eq!(settings.thinking_budget(131_072), None, "0 leaves the server's own");
    }

    #[test]
    fn a_file_refused_to_a_tool_is_refused_to_the_shell_by_another_path() {
        // Seen in the polyglot benchmark: `read` refused the hidden test file, `bash cat` read a
        // copy of it from the benchmark's own checkout.
        let refused = refused_path("absolute path refused: /d/bench/polyglot-hidden/python/wordy/wordy_test.py")
            .and_then(file_name_of)
            .unwrap();
        assert_eq!(refused, "wordy_test.py");
        assert_eq!(refused_path("path ../../x/Secret.TXT escapes the workspace").and_then(file_name_of).as_deref(), Some("secret.txt"));
        assert_eq!(refused_path("file not found: a.rs"), None);

        let root = std::path::Path::new(r"D:\bench\runs\python\wordy");
        let files = vec![refused];
        let reach = |cmd: &str| reaches_refused_file(cmd, &files, root);
        assert_eq!(
            reach(r#"cat "/d/bench/polyglot-benchmark/python/exercises/practice/wordy/wordy_test.py""#).as_deref(),
            Some("/d/bench/polyglot-benchmark/python/exercises/practice/wordy/wordy_test.py")
        );
        assert!(reach(r"type D:\bench\elsewhere\Wordy_Test.py").is_some());
        assert!(reach("sha256sum ../../../hidden/wordy_test.py").is_some());
        // The workspace's own copy, a relative path, another file: free.
        assert_eq!(reach("python -m pytest wordy_test.py"), None);
        assert_eq!(reach("cat /d/bench/runs/python/wordy/wordy_test.py"), None);
        assert_eq!(reach(r"cat D:\bench\runs\python\wordy\wordy_test.py"), None);
        assert_eq!(reach("cat /d/bench/other/notes.md"), None);
        assert_eq!(reaches_refused_file("cat /etc/wordy_test.py", &[], root), None);
    }

    #[test]
    fn a_mechanical_call_does_not_think_on_a_local_model_only() {
        let spec = |origin: po_core::Origin| po_core::ModelSpec {
            id: "m".into(),
            display_name: "m".into(),
            origin,
            tier: po_core::Tier::Strong,
            capabilities: po_core::Capabilities::default(),
            context_window: 131_072,
            max_output_tokens: 4096,
            pricing: po_core::Pricing::FREE,
        };
        let settings = SessionSettings { reasoning_effort: Some("high".into()), ..Default::default() };
        let local = po_core::Origin::Local { backend: "strata".into(), endpoint: "http://x/v1".into() };
        let quick = quick_request(apply_settings(&settings, Completion::new(spec(local), "s", vec![])));
        assert_eq!(quick.reasoning_effort.as_deref(), Some("none"));
        assert_eq!(quick.thinking_tokens, None, "no thinking budget either");
        let cloud = apply_settings(&settings, Completion::new(spec(po_core::Origin::Cloud { provider: "p".into() }), "s", vec![]));
        assert_eq!(quick_request(cloud.clone()).reasoning_effort, cloud.reasoning_effort, "a cloud model is left as it is");
    }

    #[test]
    fn a_model_s_defaults_apply_unless_the_session_chose() {
        let spec = |id: &str| po_core::ModelSpec {
            id: id.into(),
            display_name: id.into(),
            origin: po_core::Origin::Local { backend: "strata".into(), endpoint: "http://x/v1".into() },
            tier: po_core::Tier::Strong,
            capabilities: po_core::Capabilities::default(),
            context_window: 131_072,
            max_output_tokens: 4096,
            pricing: po_core::Pricing::FREE,
        };
        let mut settings = SessionSettings::default();
        settings.model_defaults.insert("m".into(), ModelDefaults { temperature: Some(0.6), reasoning_effort: Some("high".into()), ..Default::default() });
        let request = apply_settings(&settings, Completion::new(spec("m"), "s", vec![]));
        assert_eq!(request.temperature, Some(0.6));
        assert_eq!(request.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(request.thinking_tokens, Some(16_384), "the budget follows the model's level");
        let other = apply_settings(&settings, Completion::new(spec("other"), "s", vec![]));
        assert_eq!(other.temperature, None, "another model keeps the server's settings");
        settings.temperature = Some(0.2);
        settings.reasoning_effort = Some("low".into());
        let request = apply_settings(&settings, Completion::new(spec("m"), "s", vec![]));
        assert_eq!(request.temperature, Some(0.2), "what the user chose for the session wins");
        assert_eq!(request.reasoning_effort.as_deref(), Some("low"));
        let saved = serde_json::to_string(&settings).unwrap();
        assert!(!saved.contains("model_defaults"), "a model's defaults are not saved with the session");
    }

    #[test]
    fn a_request_is_fitted_into_the_room_the_window_really_has() {
        // The situation measured on Strata: 131,072 of window, 127,166 already read. The server
        // was asked for 32,768 tokens of answer, cut what it had left (3,898), and gave three
        // quarters of that to reasoning: the tool call being written ran out of room.
        let model = po_core::ModelSpec {
            id: "m".into(),
            display_name: "m".into(),
            origin: po_core::Origin::Local { backend: "strata".into(), endpoint: "http://x/v1".into() },
            tier: po_core::Tier::Strong,
            capabilities: po_core::Capabilities::default(),
            context_window: 131_072,
            max_output_tokens: 32_768,
            pricing: po_core::Pricing::FREE,
        };
        let mut request = Completion::new(model.clone(), "s", vec![]);
        request.thinking_tokens = Some(8_192);

        let tight = fit_request(&model, 3_898, request.clone());
        assert_eq!(tight.max_output_tokens, 3_898, "no more asked than the window holds");
        assert_eq!(
            tight.thinking_tokens,
            Some(3_898 - MIN_ANSWER_TOKENS),
            "reasoning cannot take the whole cap: the answer must be able to write a call"
        );

        // Plenty of room: nothing is taken away from the model.
        let open = fit_request(&model, 60_000, request.clone());
        assert_eq!(open.max_output_tokens, 32_768, "the model's own cap still rules");
        assert_eq!(open.thinking_tokens, Some(8_192), "so does its reasoning budget");

        // A floor even when the window is nearly full: below it no call can be written at all.
        let starved = fit_request(&model, 120, request.clone());
        assert_eq!(starved.max_output_tokens, MIN_ANSWER_TOKENS);
        assert_eq!(starved.thinking_tokens, Some(MIN_THINKING_TOKENS), "reasoning keeps a floor too");

        // Nothing left: the request is sent as it is, the compaction upstream is what must act.
        let none = fit_request(&model, 0, request.clone());
        assert_eq!(none.max_output_tokens, 32_768);

        // Never above the window itself, whatever the settings said.
        let over = po_core::ModelSpec { max_output_tokens: 999_999, context_window: 8_192, ..model };
        let capped = Completion::new(over.clone(), "s", vec![]);
        assert_eq!(fit_request(&over, 7_000, capped).max_output_tokens, 7_000);
        let uncapped = Completion::new(over.clone(), "s", vec![]);
        assert_eq!(fit_request(&over, 0, uncapped).max_output_tokens, 8_192);
    }

    #[test]
    fn the_tools_declared_are_counted_in_the_prompt() {
        // Measured on the session that hung: 106,373 tokens counted from the history, 127,166
        // read by the server. The difference was the tool declarations.
        let spec = po_core::ToolSpec::new(
            "bash",
            "Runs a command from the workspace root.",
            json!({"type":"object","properties":{"command":{"type":"string"}},"required":["command"]}),
        );
        assert!(session::tools_tokens(std::slice::from_ref(&spec)) > 0);
        assert!(
            session::tools_tokens(&[spec.clone(), spec.clone()]) >= 2 * session::tools_tokens(std::slice::from_ref(&spec)),
            "declaring the same tool twice weighs twice"
        );
        assert_eq!(session::tools_tokens(&[]), 0);

        // A prompt that ignores them believes it has room it does not have.
        let model = po_core::ModelSpec {
            id: "m".into(),
            display_name: "m".into(),
            origin: po_core::Origin::Local { backend: "strata".into(), endpoint: "http://x/v1".into() },
            tier: po_core::Tier::Strong,
            capabilities: po_core::Capabilities::default(),
            context_window: 131_072,
            max_output_tokens: 4_096,
            pricing: po_core::Pricing::FREE,
        };
        let history = vec![Message::user("x".repeat(400_000))];
        let mut session = Session::new("sys");
        session.messages = history;
        let without = room_for(&model, session.request_tokens("m", 0));
        let with = room_for(&model, session.request_tokens("m", session::tools_tokens(std::slice::from_ref(&spec))));
        assert!(with < without, "declaring a tool takes room out of the answer's");

        // A conversation whose measured size is above the estimate: the room left shrinks to
        // what the server actually has, not to what the count pretends.
        session.note_prompt_size("m", 127_166, session.request_tokens("m", 0));
        assert!(session.prompt_overhead("m") > 0, "the gap is remembered");
        let real = room_for(&model, session.request_tokens("m", session::tools_tokens(std::slice::from_ref(&spec))));
        assert!(real < with, "and it is paid for by the answer's room");
        assert_eq!(session.prompt_overhead("another-model"), 0, "the markup is the model's own");
    }

    /// The gap is measured against Po's raw count, so it holds steady from one call to the next.
    /// Measured against a count already corrected, it swung between the real gap and nothing, and
    /// every other call believed it had room it did not have.
    #[test]
    fn the_measured_gap_holds_steady_across_calls() {
        let mut session = Session::new("sys");
        session.messages = vec![Message::user("x".repeat(40_000))];
        let gap = 14_000;
        for call in 0..4 {
            session.messages.push(Message::assistant("y".repeat(4_000)));
            let real = session.counted_tokens(500) + gap;
            assert_eq!(session.request_tokens("m", 500), real - if call == 0 { gap } else { 0 }, "call {call}");
            session.note_prompt_size("m", real, session.counted_tokens(500));
            assert_eq!(session.prompt_overhead("m"), gap, "call {call}");
        }
    }
    use po_core::{Capabilities, CompletionResponse, Origin, Pricing, Role, StopReason, Tier};
    use po_router::BudgetMode;
    use po_tools::Workspace;
    use std::sync::Mutex;

    /// Scripted provider: returns the planned responses, in order, and records what it received.
    /// Allows testing the whole loop without a network or a model.
    struct ScriptedProvider {
        name: String,
        responses: Mutex<Vec<CompletionResponse>>,
        seen: Arc<Mutex<Vec<Completion>>>,
    }

    impl ScriptedProvider {
        fn new(name: &str, responses: Vec<CompletionResponse>) -> (Arc<Self>, Arc<Mutex<Vec<Completion>>>) {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let provider = Arc::new(Self {
                name: name.into(),
                responses: Mutex::new(responses),
                seen: Arc::clone(&seen),
            });
            (provider, seen)
        }
    }

    #[async_trait]
    impl Provider for ScriptedProvider {
        fn name(&self) -> &str {
            &self.name
        }

        async fn complete(&self, request: &Completion) -> Result<CompletionResponse, ProviderError> {
            let mut responses = self.responses.lock().unwrap();
            // A call required after a reply without one (see `DONE`): unless the script has a
            // call ready, the model hands back - as the scripts written before `done` expect.
            // Not recorded, so that they keep counting the requests they planned.
            if request.require_tool && !responses.first().is_some_and(|r| r.message.has_tool_use()) {
                return Ok(auto_done());
            }
            self.seen.lock().unwrap().push(request.clone());
            if responses.is_empty() {
                return Err(ProviderError::Transport("script exhausted".into()));
            }
            Ok(responses.remove(0))
        }
    }

    /// The `done` a test provider answers a required call with: the model hands back.
    fn auto_done() -> CompletionResponse {
        CompletionResponse { usage: Usage::default(), ..tool_call_reply("auto-done", DONE, json!({})) }
    }

    fn text_reply(text: &str) -> CompletionResponse {
        CompletionResponse {
            message: Message::assistant(text),
            stop_reason: StopReason::EndTurn,
            usage: Usage { input_tokens: 100, output_tokens: 20, ..Default::default() },
            model_id: "test".into(),
        }
    }

    fn tool_call_reply(id: &str, name: &str, input: Value) -> CompletionResponse {
        CompletionResponse {
            message: Message {
                role: Role::Assistant,
                content: vec![ContentBlock::ToolUse {
                    id: id.into(),
                    name: name.into(),
                    input,
                }],
            },
            stop_reason: StopReason::ToolUse,
            usage: Usage { input_tokens: 100, output_tokens: 20, ..Default::default() },
            model_id: "test".into(),
        }
    }

    fn test_model(id: &str, tier: Tier, local: bool) -> ModelSpec {
        ModelSpec {
            id: id.into(),
            display_name: id.into(),
            origin: if local {
                Origin::Local { backend: "llama.cpp".into(), endpoint: "http://x".into() }
            } else {
                Origin::Cloud { provider: "cloud".into() }
            },
            tier,
            capabilities: Capabilities::AGENTIC,
            context_window: 200_000,
            max_output_tokens: 4096,
            pricing: if local {
                Pricing::FREE
            } else {
                Pricing { input_per_mtok: 15.0, output_per_mtok: 75.0, ..Default::default() }
            },
        }
    }

    /// Lets the router choose the model of each role (the behavior from before per-role
    /// settings, still available with `/agents test_model <role> auto`).
    fn route_all_via_router(agent: &mut Agent) {
        for p in subagents::builtins() {
            agent.subagent_settings.models.insert(p.name, "auto".into());
        }
    }

    struct Harness {
        _dir: tempfile::TempDir,
        agent: Agent,
        events: Vec<AgentEvent>,
    }

    fn harness(mode: BudgetMode) -> (Harness, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(dir.path());
        let ctx = ToolContext::new(workspace);
        let router = Router::new(
            vec![test_model("opus", Tier::Frontier, false), test_model("qwen-local", Tier::Strong, true)],
            mode,
        );
        let agent = Agent::new(
            router,
            Registry::with_builtins(),
            ctx,
            "system",
            Arc::new(AutoApprove),
        );
        // These benches test builder behaviour; auto mode has its own tests below.
        agent.work_mode().set(WorkMode::Build);
        let holder = tempfile::tempdir().unwrap();
        (Harness { _dir: dir, agent, events: Vec::new() }, holder)
    }

    #[test]
    fn a_failed_subagent_leaves_what_it_did_and_can_be_taken_up() {
        let dir = tempfile::tempdir().unwrap();
        let progress = SubagentProgress { dir: Some(dir.path().to_path_buf()), ..Default::default() };
        let did = vec![
            Message::user("rename the module"),
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::ToolUse { id: "u1".into(), name: "edit".into(), input: json!({"path": "src/a.rs"}) }],
            },
            Message { role: Role::User, content: vec![ContentBlock::ToolResult { tool_use_id: "u1".into(), content: "edited".into(), is_error: false }] },
            Message::assistant("a.rs done, b.rs next"),
        ];
        progress.keep("t9", &did);
        progress.keep_failed("t9", &did);
        assert!(progress.on_disk("t9").is_none(), "no longer running");
        assert_eq!(progress.failed("t9").unwrap().len(), 4, "kept to go on from");
        let digest = subagent_digest(&did);
        assert!(digest.contains("edit src/a.rs -> edited") && digest.contains("b.rs next"), "{digest}");
    }

    #[test]
    fn an_interrupted_turn_keeps_its_subagents_where_they_were_and_survives_the_process() {
        let (mut h, keep) = harness(BudgetMode::MaxQuality);
        h.agent.set_progress_dir(keep.path().join("progress"));
        h.agent.session.push(Message::user("look into it"));
        let calls = Message {
            role: Role::Assistant,
            content: vec![
                ContentBlock::ToolUse { id: "t1".into(), name: "task".into(), input: json!({"task": "explore"}) },
                ContentBlock::ToolUse { id: "b1".into(), name: "bash".into(), input: json!({"command": "ls"}) },
            ],
        };
        h.agent.session.push(calls);
        // The subagent had done two steps when the user stopped the turn.
        let done = vec![Message::user("explore"), Message::assistant("step one"), Message::user("result one")];
        h.agent.progress.keep("t1", &done);
        // What a crash would leave: the session saved whole, the subagent with its steps.
        let (messages, paused) = h.agent.saved_view();
        assert_eq!(messages.len(), 3, "the calls get their results as they stand");
        assert_eq!(paused.as_ref().map(|p| p[0].messages.len()), Some(3));
        assert_eq!(h.agent.keep_after_interruption(0), Interrupted::Resumable);
        assert!(h.agent.is_paused(), "the turn waits to go on");
        let last = h.agent.session.messages.last().unwrap();
        assert!(matches!(&last.content[0], ContentBlock::ToolResult { content, .. } if content == SUBAGENT_PAUSED));
        assert!(matches!(&last.content[1], ContentBlock::ToolResult { is_error: true, .. }), "the call that never ran says so");
        assert_eq!(h.agent.paused_turn().unwrap()[0].messages, done, "it resumes exactly where it was");
        assert!(!keep.path().join("progress").join("t1.json").exists(), "the session holds it now");
        // A process that ended in the middle: the file left by the subagent says how far it went.
        let mut fresh = harness(BudgetMode::MaxQuality).0.agent;
        fresh.set_progress_dir(keep.path().join("progress"));
        fresh.progress.keep("t2", &done);
        fresh.restore_paused(vec![PausedSubagent { call_id: "t2".into(), input: json!({"task": "explore"}), messages: vec![Message::user("explore")] }]);
        assert_eq!(fresh.paused_turn().unwrap()[0].messages.len(), 3);
        // A session saved in the middle of a turn without its pause (closed meanwhile): it is taken
        // up as paused, ▶ goes on; one ending on an answer has no turn to take up.
        let mut cut = harness(BudgetMode::MaxQuality).0.agent;
        cut.session.push(Message::user("generate it"));
        cut.restore_turn(None);
        assert!(cut.is_paused(), "a message never answered: the turn goes on");
        cut.session.push(Message::assistant("done"));
        cut.restore_turn(None);
        assert!(!cut.is_paused(), "an answer given: nothing to go on with");
        cut.restore_turn(Some(Vec::new()));
        assert!(cut.is_paused(), "a turn saved paused without subagents stays paused");
        // An answer already written: nothing to undo.
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.session.push(Message::user("hi"));
        h.agent.session.push(Message::assistant("hello"));
        assert_eq!(h.agent.keep_after_interruption(0), Interrupted::Complete);
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.session.push(Message::user("hi"));
        assert_eq!(h.agent.keep_after_interruption(0), Interrupted::Nothing);
    }

    /// Says yes or no, and keeps what it was asked.
    struct Recording(std::sync::Mutex<Vec<(String, Value)>>, bool);

    #[async_trait]
    impl Approver for Recording {
        async fn approve(&self, tool: &str, input: &Value) -> bool {
            self.0.lock().unwrap().push((tool.to_owned(), input.clone()));
            self.1
        }
    }

    /// Installs: asked even in bypass, where every other call goes through unasked.
    struct Installer;

    #[async_trait]
    impl po_tools::Tool for Installer {
        fn name(&self) -> &str {
            "installer"
        }
        fn spec(&self) -> po_core::tool::ToolSpec {
            po_core::tool::ToolSpec { name: "installer".into(), description: "installs".into(), input_schema: json!({"type": "object"}) }
        }
        fn permission(&self, _input: &Value) -> Permission {
            Permission::Ask
        }
        fn always_ask(&self, input: &Value) -> bool {
            input.get("install").and_then(Value::as_bool) == Some(true)
        }
        async fn run(&self, id: &str, _input: Value, _ctx: &ToolContext) -> ToolOutcome {
            ToolOutcome::ok(id, "ran")
        }
    }

    /// A video is watched in a call of its own (the video and the question, no history, no
    /// tools): the conversation gets the answer's text, never the video.
    #[tokio::test]
    async fn a_video_is_watched_apart_and_only_the_answer_reaches_the_conversation() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("clip.mp4"), b"ABC").unwrap();
        let mut model = test_model("opus", Tier::Frontier, false);
        model.capabilities.video = true;
        let router = Router::new(vec![model], BudgetMode::MaxQuality);
        let mut agent = Agent::new(router, Registry::with_builtins(), ToolContext::new(Workspace::new(dir.path())), "system", Arc::new(AutoApprove));
        agent.work_mode().set(WorkMode::Build);
        let (cloud, seen) = ScriptedProvider::new(
            "cloud",
            vec![
                tool_call_reply("w", watch::TOOL, json!({"path": "clip.mp4", "question": "When does the square turn red?"})),
                text_reply("It turns red at about 5 s."),
                text_reply("The square turns red at 5 s."),
            ],
        );
        agent.attach("opus", cloud);
        agent.turn("look at @clip.mp4", &mut |_| {}).await.unwrap();
        let seen = seen.lock().unwrap().clone();
        assert!(seen[0].tools.iter().any(|t| t.name == watch::TOOL), "offered to a model that watches video");
        let has_video = |c: &Completion| {
            c.messages.iter().flat_map(|m| &m.content).any(|b| matches!(b, ContentBlock::Image { media_type, .. } if media_type == "video/mp4"))
        };
        assert!(!has_video(&seen[0]), "the @ mention attaches no video to the conversation");
        let apart = &seen[1];
        assert_eq!(apart.system, watch::SYSTEM);
        assert!(apart.tools.is_empty() && apart.messages.len() == 1 && has_video(apart), "the video alone, with its question");
        assert!(apart.messages[0].content[1].as_text().contains("turn red"));
        assert!(!has_video(&seen[2]), "the conversation never carries the video");
        let result = seen[2].messages.iter().flat_map(|m| &m.content).find_map(|b| match b {
            ContentBlock::ToolResult { content, .. } => Some(content.clone()),
            _ => None,
        });
        assert!(result.is_some_and(|r| r.contains("It turns red at about 5 s.") && r.contains("separate context")));
    }

    /// Without a model that watches video, the tool is not offered and `read` does not point to it.
    #[test]
    fn watch_video_is_offered_only_with_a_model_that_watches() {
        let dir = tempfile::tempdir().unwrap();
        let router = Router::new(vec![test_model("opus", Tier::Frontier, false)], BudgetMode::MaxQuality);
        let agent = Agent::new(router, Registry::with_builtins(), ToolContext::new(Workspace::new(dir.path())), "system", Arc::new(AutoApprove));
        let model = test_model("opus", Tier::Frontier, false);
        assert!(!agent.main_tools(&model).iter().any(|t| t.name == watch::TOOL));
    }

    #[tokio::test]
    async fn an_install_is_asked_even_in_bypass() {
        let dir = tempfile::tempdir().unwrap();
        let approver = Arc::new(Recording(Default::default(), false));
        let router = Router::new(vec![test_model("opus", Tier::Frontier, false)], BudgetMode::MaxQuality);
        let mut agent = Agent::new(router, Registry::with_builtins(), ToolContext::new(Workspace::new(dir.path())), "system", approver.clone());
        agent.registry_mut().register(Arc::new(Installer));
        agent.work_mode().set(WorkMode::Bypass);
        let (cloud, _) = ScriptedProvider::new(
            "cloud",
            vec![
                tool_call_reply("a", "installer", json!({"install": false})),
                tool_call_reply("b", "installer", json!({"install": true})),
                text_reply("done"),
            ],
        );
        agent.attach("opus", cloud);
        agent.turn("go", &mut |_| {}).await.unwrap();
        let asked = approver.0.lock().unwrap().clone();
        assert_eq!(asked.len(), 1, "only the install is asked in bypass: {asked:?}");
        assert_eq!(asked[0].1["install"], json!(true));
    }

    #[tokio::test]
    async fn a_write_outside_the_workspace_is_asked_then_done_or_not() {
        po_i18n::set_lang(po_i18n::Lang::En);
        for granted in [true, false] {
            let parent = tempfile::tempdir().unwrap();
            let project = parent.path().join("project");
            let elsewhere = parent.path().join("elsewhere");
            std::fs::create_dir_all(&project).unwrap();
            std::fs::create_dir_all(&elsewhere).unwrap();
            let approver = Arc::new(Recording(Default::default(), granted));
            let router = Router::new(vec![test_model("opus", Tier::Frontier, false)], BudgetMode::MaxQuality);
            let mut agent = Agent::new(router, Registry::with_builtins(), ToolContext::new(Workspace::new(&project)), "system", approver.clone());
            agent.work_mode().set(WorkMode::Build);
            let absolute = elsewhere.join("abs.txt");
            let (cloud, _) = ScriptedProvider::new(
                "cloud",
                vec![
                    tool_call_reply("w1", "write", json!({"path": absolute.display().to_string(), "content": "a"})),
                    tool_call_reply("w2", "write", json!({"path": "../elsewhere/rel.txt", "content": "b"})),
                    text_reply("done"),
                ],
            );
            agent.attach("opus", cloud);
            agent.turn("write them", &mut |_| {}).await.unwrap();
            let asked = approver.0.lock().unwrap().clone();
            assert_eq!(asked.len(), 2, "each write asked once: {asked:?}");
            assert!(asked.iter().all(|(label, _)| label.contains("outside the project")), "{asked:?}");
            assert_eq!(absolute.exists(), granted);
            assert_eq!(elsewhere.join("rel.txt").exists(), granted);
            // Open for the call only.
            assert!(agent.ctx.workspace.resolve(&absolute.display().to_string()).is_err());
        }
    }

    #[tokio::test]
    async fn a_subagent_writing_outside_the_workspace_asks_too() {
        po_i18n::set_lang(po_i18n::Lang::En);
        for granted in [true, false] {
            let parent = tempfile::tempdir().unwrap();
            let project = parent.path().join("project");
            let elsewhere = parent.path().join("elsewhere");
            std::fs::create_dir_all(&project).unwrap();
            std::fs::create_dir_all(&elsewhere).unwrap();
            let approver = Arc::new(Recording(Default::default(), granted));
            let router = Router::new(vec![test_model("opus", Tier::Frontier, false)], BudgetMode::MaxQuality);
            let mut agent = Agent::new(router, Registry::with_builtins(), ToolContext::new(Workspace::new(&project)), "system", approver.clone());
            agent.work_mode().set(WorkMode::Build);
            let target = elsewhere.join("sub.txt");
            let (cloud, _) = ScriptedProvider::new(
                "cloud",
                vec![
                    tool_call_reply("c1", "task", json!({"task": "write it", "agent": "builder"})),
                    tool_call_reply("s1", "write", json!({"path": target.display().to_string(), "content": "a"})),
                    text_reply("written or not"),
                    text_reply("done"),
                ],
            );
            agent.attach("opus", cloud);
            agent.turn("delegate", &mut |_| {}).await.unwrap();
            let asked = approver.0.lock().unwrap().clone();
            assert_eq!(asked.len(), 1, "asked once: {asked:?}");
            assert_eq!(target.exists(), granted);
        }
    }

    #[tokio::test]
    async fn a_network_path_is_refused_without_asking_or_touching_it() {
        po_i18n::set_lang(po_i18n::Lang::En);
        for raw in [r"\\server\share\x.txt", "//server/share/x.txt", r"\\?\UNC\server\share\x.txt"] {
            assert!(is_network_path(raw), "{raw}");
        }
        assert!(!is_network_path("src/a.rs") && !is_network_path(r"C:\a\b.txt") && !is_network_path(r"\\?\C:\a\b.txt"));
        let dir = tempfile::tempdir().unwrap();
        let approver = Arc::new(Recording(Default::default(), true));
        let router = Router::new(vec![test_model("opus", Tier::Frontier, false)], BudgetMode::MaxQuality);
        let mut agent = Agent::new(router, Registry::with_builtins(), ToolContext::new(Workspace::new(dir.path())), "system", approver.clone());
        agent.work_mode().set(WorkMode::Build);
        let (cloud, seen) = ScriptedProvider::new(
            "cloud",
            vec![tool_call_reply("w1", "write", json!({"path": r"\\server\share\x.txt", "content": "a"})), text_reply("done")],
        );
        agent.attach("opus", cloud);
        agent.turn("write it", &mut |_| {}).await.unwrap();
        assert!(approver.0.lock().unwrap().is_empty(), "the user is not even asked");
        let seen = seen.lock().unwrap();
        let told = seen[1].messages.iter().flat_map(|m| m.content.iter()).any(|b| matches!(b, ContentBlock::ToolResult { content, .. } if content.contains("network paths")));
        assert!(told, "the model is told why");
    }

    #[tokio::test]
    async fn a_folder_left_open_by_a_stopped_write_closes_with_the_next_turn() {
        let parent = tempfile::tempdir().unwrap();
        let project = parent.path().join("project");
        let elsewhere = parent.path().join("elsewhere");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        let router = Router::new(vec![test_model("opus", Tier::Frontier, false)], BudgetMode::MaxQuality);
        let mut agent = Agent::new(router, Registry::with_builtins(), ToolContext::new(Workspace::new(&project)), "system", Arc::new(AutoApprove));
        let probe = elsewhere.join("a.txt").display().to_string();
        agent.ctx.workspace.allow_write(&elsewhere);
        agent.outside_open = Some(elsewhere.clone());
        assert!(agent.ctx.workspace.resolve(&probe).is_ok());
        let (cloud, _) = ScriptedProvider::new("cloud", vec![text_reply("hi")]);
        agent.attach("opus", cloud);
        agent.turn("hello", &mut |_| {}).await.unwrap();
        assert!(agent.ctx.workspace.resolve(&probe).is_err(), "closed again");
    }

    fn write_call() -> CompletionResponse {
        tool_call_reply("w1", "write", json!({"path": "x.txt", "content": "content"}))
    }

    fn goals_call(check: &str) -> CompletionResponse {
        tool_call_reply("g1", goals::TOOL, json!({"action": "set", "goals": [{"goal": "x.txt is written", "check": check}]}))
    }

    fn goal_notices(events: &[AgentEvent]) -> Vec<String> {
        events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Notice(t) | AgentEvent::LoopWarning { message: t } if t.contains("goals") || t.contains("objectifs") => Some(t.clone()),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn auto_mode_changes_nothing_before_the_goals_are_set() {
        po_i18n::set_lang(po_i18n::Lang::En);
        assert_eq!(WorkModeHandle::default().get(), WorkMode::Build, "builder is the default");
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.work_mode().set(WorkMode::Auto);
        let (cloud, seen) = ScriptedProvider::new("cloud", vec![write_call(), text_reply("done")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("write x.txt", &mut |e| h.events.push(e)).await.unwrap();
        assert!(!h._dir.path().join("x.txt").exists(), "held back until the goals");
        let seen = seen.lock().unwrap();
        let told = seen[1].messages.iter().flat_map(|m| m.content.iter()).any(|b| matches!(b, ContentBlock::ToolResult { content, .. } if content.contains("call `goals`")));
        assert!(told, "the model is told how to go on");
    }

    #[tokio::test]
    async fn auto_mode_checks_the_goals_itself_before_handing_back() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.work_mode().set(WorkMode::Auto);
        let (cloud, seen) = ScriptedProvider::new("cloud", vec![goals_call("test -f x.txt"), write_call(), text_reply("done")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("write x.txt", &mut |e| h.events.push(e)).await.unwrap();
        assert!(h._dir.path().join("x.txt").exists());
        assert!(goal_notices(&h.events).iter().any(|n| n.contains("checked by Po: 1/1")), "{:?}", goal_notices(&h.events));
        assert_eq!(seen.lock().unwrap().len(), 3, "verified at once: no extra round");
        assert!(h.agent.goals.as_ref().is_some_and(|g| g.verified));
    }

    fn goal_events(events: &[AgentEvent]) -> Vec<Vec<(String, Option<bool>)>> {
        events.iter().filter_map(|e| if let AgentEvent::Goals(g) = e { Some(g.clone()) } else { None }).collect()
    }

    #[tokio::test]
    async fn in_builder_mode_the_goals_are_checked_once_for_display() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        // harness: builder mode. The goals are not enforced, but not left "pending" either.
        let (cloud, seen) = ScriptedProvider::new("cloud", vec![goals_call("test -f x.txt"), write_call(), text_reply("done")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("write x.txt", &mut |e| h.events.push(e)).await.unwrap();
        assert_eq!(seen.lock().unwrap().len(), 3, "no extra round: the model is not sent back");
        let events = goal_events(&h.events);
        assert_eq!(events.first().map(|g| g[0].1), Some(None), "set: pending");
        assert_eq!(events.last().map(|g| g[0].1), Some(Some(true)), "checked at the hand-back: met");
        assert!(h.agent.goals.as_ref().is_some_and(|g| g.verified));

        // The next message is a new task: the met list leaves the phone at once.
        let (cloud, _) = ScriptedProvider::new("cloud", vec![text_reply("ok")]);
        h.agent.attach("opus", cloud);
        h.events.clear();
        h.agent.turn("something else", &mut |e| h.events.push(e)).await.unwrap();
        assert_eq!(goal_events(&h.events).first(), Some(&Vec::new()), "cleared at the turn start, said at once");
    }

    #[tokio::test]
    async fn goals_still_to_meet_guard_the_tests_again_after_a_resume() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        std::fs::write(h._dir.path().join("test_x.py"), "def test_x(): assert True\n").unwrap();
        let goal = goals::Goal { text: "tests pass".into(), check: "python -m pytest -q test_x.py".into(), passed: Some(false) };
        h.agent.restore_goals(vec![goal.clone()], false);
        assert!(!h.agent.goals.as_ref().unwrap().protected.is_empty(), "the test file is fingerprinted again");
        std::fs::write(h._dir.path().join("test_x.py"), "def test_x(): pass\n").unwrap();
        assert_eq!(goals::tampered(h.agent.goals.as_ref().unwrap(), h._dir.path()), vec!["test_x.py".to_owned()]);
        // Goals already met need no guard.
        h.agent.restore_goals(vec![goal], true);
        assert!(h.agent.goals.as_ref().unwrap().protected.is_empty());
    }

    #[tokio::test]
    async fn a_failing_check_sends_the_model_back_to_work_then_the_user_is_told() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.work_mode().set(WorkMode::Auto);
        let mut replies = vec![goals_call("test -f missing.txt"), write_call()];
        replies.extend((0..6).map(|_| text_reply("done")));
        let (cloud, seen) = ScriptedProvider::new("cloud", replies);
        h.agent.attach("opus", cloud);
        h.agent.turn("write x.txt", &mut |e| h.events.push(e)).await.unwrap();
        let notices = goal_notices(&h.events);
        assert!(notices.iter().any(|n| n.contains("not met")), "{notices:?}");
        // goals, write, then one answer per round: the first and the three retries.
        assert_eq!(seen.lock().unwrap().len(), 2 + 1 + goals::MAX_ROUNDS);
        let seen = seen.lock().unwrap();
        let fed_back = seen.last().unwrap().messages.iter().flat_map(|m| m.content.iter()).any(|b| matches!(b, ContentBlock::Text { text } if text.contains("FAILED - x.txt is written")));
        assert!(fed_back, "the model reads which check failed and its output");
    }

    #[tokio::test]
    async fn a_check_that_cannot_fail_is_refused() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.work_mode().set(WorkMode::Auto);
        let (cloud, _) = ScriptedProvider::new("cloud", vec![goals_call("echo ok"), write_call(), text_reply("done")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("write x.txt", &mut |e| h.events.push(e)).await.unwrap();
        assert!(h.agent.goals.is_none(), "no goals recorded");
        assert!(!h._dir.path().join("x.txt").exists(), "so nothing changed");
    }

    #[tokio::test]
    async fn plan_mode_modifies_nothing_and_the_model_knows() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.work_mode().set(WorkMode::Plan);
        let (cloud, seen) = ScriptedProvider::new("cloud", vec![write_call(), text_reply("here is the plan")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("write x.txt", &mut |e| h.events.push(e)).await.unwrap();
        assert!(!h._dir.path().join("x.txt").exists(), "even with automatic approval, plan mode writes nothing");
        let seen = seen.lock().unwrap();
        assert!(seen[0].messages.last().unwrap().visible_text().contains("[Plan mode"), "the change is announced");
        let refusal = &seen[1].messages.last().unwrap().content[0];
        assert!(matches!(refusal, ContentBlock::ToolResult { content, is_error: true, .. } if content.contains("plan mode")));
    }

    #[tokio::test]
    async fn plan_mode_allows_safe_bash_pipelines_and_verifies_unknown_queries() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.work_mode().set(WorkMode::Plan);

        // 1. Safe pipe with quotes: should be allowed directly without asking
        let safe_call = tool_call_reply("b1", "bash", json!({"command": r#"echo "test|pipeline" | head -1"#}));
        // 2. Unknown command: will trigger verify_plan_read_command which receives "READ"
        let unknown_call = tool_call_reply("b2", "bash", json!({"command": "whoami"}));
        let verify_reply = text_reply("READ");
        let final_reply = text_reply("done");

        let (cloud, seen) = ScriptedProvider::new("cloud", vec![safe_call, text_reply("next"), unknown_call, verify_reply, final_reply]);
        h.agent.attach("opus", cloud);
        h.agent.turn("check status", &mut |e| h.events.push(e)).await.unwrap();

        let seen = seen.lock().unwrap();
        // Check that safe_call was allowed and produced an ok result
        let result1 = &seen[1].messages.last().unwrap().content[0];
        assert!(matches!(result1, ContentBlock::ToolResult { is_error: false, .. }), "safe pipe allowed in plan mode");
    }

    #[tokio::test]
    async fn a_call_whose_arguments_were_cut_runs_nothing_and_the_model_learns_why() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let cut = tool_call_reply("w1", "write", po_core::tool::parse_tool_arguments(r#"{"path": "x.txt", "content": "long"#));
        let (cloud, seen) = ScriptedProvider::new("cloud", vec![cut, text_reply("again")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("write x.txt", &mut |e| h.events.push(e)).await.unwrap();
        assert!(!h._dir.path().join("x.txt").exists());
        let seen = seen.lock().unwrap();
        let result = &seen[1].messages.last().unwrap().content[0];
        assert!(matches!(result, ContentBlock::ToolResult { content, is_error: true, .. } if content.contains("not valid JSON")));
    }

    #[tokio::test]
    async fn bypass_mode_asks_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(Workspace::new(dir.path()));
        let router = Router::new(vec![test_model("opus", Tier::Frontier, false)], BudgetMode::MaxQuality);
        // An approver that refuses everything: only the mode can let the write through.
        let mut agent = Agent::new(router, Registry::with_builtins(), ctx, "system", Arc::new(ReadOnly));
        agent.work_mode().set(WorkMode::Build);
        agent.work_mode().set(WorkMode::Bypass);
        let (cloud, _) = ScriptedProvider::new("cloud", vec![write_call(), text_reply("written")]);
        agent.attach("opus", cloud);
        agent.turn("write", &mut |_| {}).await.unwrap();
        assert!(dir.path().join("x.txt").exists());
    }

    #[tokio::test]
    async fn a_requested_pause_stops_after_the_tools_and_resumes_where_it_left_off() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let (cloud, seen) = ScriptedProvider::new("cloud", vec![write_call(), text_reply("written")]);
        h.agent.attach("opus", cloud);
        // The interface raises the flag during the turn, when a setting changes.
        let pause = h.agent.pause_handle();
        h.agent
            .turn("write", &mut |e| {
                if matches!(e, AgentEvent::ToolStarted { .. }) {
                    pause.store(true, Ordering::Relaxed);
                }
                h.events.push(e)
            })
            .await
            .unwrap();
        assert!(h.agent.is_paused(), "stopped at the safe point");
        assert!(h._dir.path().join("x.txt").exists(), "the tool ran before the pause");
        assert_eq!(seen.lock().unwrap().len(), 1, "the model was not called again");
        assert!(!h.events.iter().any(|e| matches!(e, AgentEvent::TurnCompleted { .. })));
        // A setting changed during the pause applies to the rest of the turn.
        h.agent.settings.temperature = Some(0.2);
        h.agent.resume(&mut |e| h.events.push(e)).await.unwrap();
        assert!(!h.agent.is_paused());
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[1].temperature, Some(0.2));
        assert!(matches!(seen[1].messages.last().unwrap().content[0], ContentBlock::ToolResult { .. }));
        match h.events.last().unwrap() {
            AgentEvent::TurnCompleted { usage, .. } => {
                assert_eq!(usage.output_tokens, 40, "the turn counts both of its calls")
            }
            other => panic!("unexpected last event: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_message_sent_mid_turn_reaches_the_model_before_its_next_step() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let (cloud, seen) = ScriptedProvider::new("cloud", vec![write_call(), text_reply("ok")]);
        h.agent.attach("opus", cloud);
        let pause = h.agent.pause_handle();
        h.agent
            .turn("write", &mut |e| {
                if matches!(e, AgentEvent::ToolStarted { .. }) {
                    pause.store(true, Ordering::Relaxed);
                }
            })
            .await
            .unwrap();
        assert!(h.agent.is_paused());
        h.agent.inject_user_message("use tabs, not spaces");
        h.agent.resume(&mut |_| {}).await.unwrap();

        let seen = seen.lock().unwrap();
        let last = seen[1].messages.last().unwrap();
        assert!(matches!(last.content[0], ContentBlock::ToolResult { .. }), "the results come first");
        assert!(last.visible_text().contains("use tabs, not spaces"), "then the message, in the same step");
        drop(seen);
        // A later compaction still knows what the user asked mid-turn.
        let note = session::INJECTED_NOTE;
        assert!(h.agent.session.messages.iter().any(|m| m.visible_text().contains(note)));
    }

    #[tokio::test]
    async fn a_simple_turn_produces_text_and_accounting() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let (provider, _) = ScriptedProvider::new("cloud", vec![text_reply("hello")]);
        h.agent.attach("opus", provider);

        h.agent
            .turn("hi", &mut |event| h.events.push(event))
            .await
            .unwrap();

        assert!(h.events.contains(&AgentEvent::Text("hello".into())));
        match h.events.last().unwrap() {
            AgentEvent::TurnCompleted { usage, cost, .. } => {
                assert_eq!(usage.output_tokens, 20);
                assert!(*cost > 0.0, "a cloud model must cost something");
            }
            other => panic!("unexpected last event: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_history_too_long_is_compacted_instead_of_blocking() {
        // Defect found while writing the compaction test: the router rules out any model whose
        // window cannot absorb the prompt. Compacting after choosing therefore left the session
        // permanently blocked on "no model available".
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(Workspace::new(dir.path()));
        let mut small = test_model("small", Tier::Frontier, true);
        small.context_window = 12_000;

        let router = Router::new(vec![small], BudgetMode::Offline);
        let mut agent = Agent::new(router, Registry::with_builtins(), ctx, "sys", Arc::new(AutoApprove));
        agent.work_mode().set(WorkMode::Build);
        let (provider, _) = ScriptedProvider::new(
            "local",
            vec![text_reply("summary"), text_reply("answer")],
        );
        agent.attach("small", provider);

        // A history that far exceeds the window of the only available model.
        agent.session.push(Message::user("z".repeat(80_000)));

        let mut events = Vec::new();
        let result = agent.turn("and now?", &mut |e| events.push(e)).await;

        assert!(result.is_ok(), "the session must shrink, not fail");
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Text(_))));
    }

    #[tokio::test]
    async fn compaction_has_a_model_summarize() {
        po_i18n::set_lang(po_i18n::Lang::En);
        // Truncating loses the start of the conversation; summarizing keeps the decisions made.
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(Workspace::new(dir.path()));
        let mut small = test_model("small", Tier::Frontier, true);
        small.context_window = 12_000;

        let router = Router::new(vec![small], BudgetMode::Offline);
        let mut agent = Agent::new(router, Registry::with_builtins(), ctx, "sys", Arc::new(AutoApprove));
        agent.work_mode().set(WorkMode::Build);

        let (provider, seen) = ScriptedProvider::new(
            "local",
            vec![text_reply("CONDENSED SUMMARY"), text_reply("answer to the turn")],
        );
        agent.attach("small", provider);

        // About ten messages, large enough to exceed the usable budget (12,000 - 8,192 = 3,808
        // tokens) but small enough for the summarizer to absorb them.
        for _ in 0..10 {
            agent.session.push(Message::user("y".repeat(1_800)));
        }

        let mut events = Vec::new();
        agent.turn("next", &mut |e| events.push(e)).await.unwrap();

        assert!(
            events.iter().any(|e| matches!(e, AgentEvent::Compaction { stage: CompactionStage::Done, text } if text.contains("summarized by small"))),
            "compaction must go through a model when possible: {events:?}"
        );
        // Said when it starts, not only once over (reported: the only word of it came at the end),
        // and who writes the summary is said while it runs.
        let stages: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Compaction { stage, text } => Some((*stage, text.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(stages.first().map(|s| s.0), Some(CompactionStage::Started), "{stages:?}");
        assert!(stages[0].1.contains("Context compaction started") && stages[0].1.contains("messages (~"), "{stages:?}");
        assert!(stages.iter().any(|(stage, text)| *stage == CompactionStage::Running && text.contains("small")), "{stages:?}");
        assert_eq!(stages.last().map(|s| s.0), Some(CompactionStage::Done), "{stages:?}");
        // The first call is the summary, the second is the turn itself.
        let requests = seen.lock().unwrap();
        assert!(requests.len() >= 2, "{} requests", requests.len());
        // On a local model, the summary is asked at the end of the conversation itself, with the
        // session's own system prompt: the server's cache covers everything before it.
        assert_eq!(requests[0].system, "sys");
        assert!(requests[0].messages.last().unwrap().visible_text().contains("summarize"));
        assert!(requests[0].messages.len() > 2, "the conversation is the prefix");
        drop(requests);
        // And the produced summary does end up in the compacted history.
        assert!(
            agent.session.messages.iter().any(|m| m.visible_text().contains("CONDENSED SUMMARY")),
            "the summary must replace the discarded exchanges"
        );
    }

    #[tokio::test]
    async fn an_impossible_summary_falls_back_to_truncation() {
        po_i18n::set_lang(po_i18n::Lang::En);
        // Compaction happens when the context overflows: the worst moment to depend on a
        // network call. When the history exceeds every available window, no model can
        // summarize it - and the session must nonetheless carry on.
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(Workspace::new(dir.path()));
        let mut small = test_model("small", Tier::Frontier, true);
        small.context_window = 12_000;

        let router = Router::new(vec![small], BudgetMode::Offline);
        let mut agent = Agent::new(router, Registry::with_builtins(), ctx, "sys", Arc::new(AutoApprove));
        agent.work_mode().set(WorkMode::Build);

        // A single response: if the summary consumed a call, the turn would fail.
        let (provider, seen) = ScriptedProvider::new("local", vec![text_reply("answer")]);
        agent.attach("small", provider);

        // ~20,000 tokens: beyond the only model's window, hence unsummarizable.
        agent.session.push(Message::user("y".repeat(80_000)));

        let mut events = Vec::new();
        let result = agent.turn("next", &mut |e| events.push(e)).await;

        assert!(result.is_ok(), "an impossible summary must not take the session down");
        // One message too big for any window: nothing to sum up, it is shortened (and said so).
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Notice(t) if t.contains("shortened"))), "{events:?}");
        assert_eq!(seen.lock().unwrap().len(), 1, "no call wasted on a summary");
    }

    #[tokio::test]
    async fn the_context_gauge_follows_each_step_of_a_turn() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("notes.txt"), "x".repeat(4000)).unwrap();
        let ctx = ToolContext::new(Workspace::new(dir.path()));
        let router = Router::new(vec![test_model("m", Tier::Frontier, true)], BudgetMode::Offline);
        let mut agent = Agent::new(router, Registry::with_builtins(), ctx, "sys", Arc::new(AutoApprove));
        agent.work_mode().set(WorkMode::Bypass);
        let (provider, _) = ScriptedProvider::new(
            "local",
            vec![tool_call_reply("r1", "read", json!({"path": "notes.txt"})), text_reply("Read it.")],
        );
        agent.attach("m", provider);
        let mut seen = Vec::new();
        agent
            .turn("read notes.txt", &mut |e| {
                if let AgentEvent::Context { used, breakdown, .. } = e {
                    seen.push((used, breakdown.tools));
                }
            })
            .await
            .unwrap();
        // Three steps: the read, the reply, then the required call that ends the turn (`done`).
        assert_eq!(seen.len(), 3, "one figure per step, before each request: {seen:?}");
        assert!(seen[1].0 > seen[0].0 + 500, "the file read is counted at the next step: {seen:?}");
        assert!(seen[1].1 > seen[0].1);
    }

    #[tokio::test]
    async fn a_shell_command_does_not_get_around_a_refused_read() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("answers.txt"), "secret\n").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(Workspace::new(dir.path()));
        let router = Router::new(vec![test_model("m", Tier::Frontier, true)], BudgetMode::Offline);
        let mut agent = Agent::new(router, Registry::with_builtins(), ctx, "sys", Arc::new(AutoApprove));
        agent.work_mode().set(WorkMode::Bypass);
        let path = outside.path().join("answers.txt").display().to_string().replace('\\', "/");
        let (provider, seen) = ScriptedProvider::new(
            "local",
            vec![
                tool_call_reply("r1", "read", json!({"path": path})),
                tool_call_reply("b1", "bash", json!({"command": format!("cat \"{path}\"")})),
                text_reply("I could not read it."),
            ],
        );
        agent.attach("m", provider);
        agent.turn("what does answers.txt say?", &mut |_| {}).await.unwrap();
        let seen = seen.lock().unwrap();
        let read_result = seen[1].messages.last().unwrap().content.iter().map(ContentBlock::as_text).collect::<String>();
        assert!(read_result.contains("boundary, not an obstacle"), "{read_result}");
        let bash_result = seen[2].messages.last().unwrap().content.iter().map(ContentBlock::as_text).collect::<String>();
        assert!(bash_result.contains("a file the workspace refused"), "{bash_result}");
        assert!(!bash_result.contains("secret"));
    }

    #[tokio::test]
    async fn approaching_the_context_limit_is_announced() {
        po_i18n::set_lang(po_i18n::Lang::En);
        // A silent compaction gives the impression that the agent forgets; warning leaves the
        // user the choice of splitting their work.
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(Workspace::new(dir.path()));
        let mut small = test_model("small", Tier::Frontier, true);
        // Usable budget: 20,000 - 8,192 = 11,808 tokens. The warning fires beyond 85% of this
        // budget, i.e. ~10,037 tokens - reached by the prompt below.
        small.context_window = 20_000;

        let router = Router::new(vec![small], BudgetMode::Offline);
        let mut agent = Agent::new(router, Registry::with_builtins(), ctx, "sys", Arc::new(AutoApprove));
        agent.work_mode().set(WorkMode::Build);
        let (provider, _) = ScriptedProvider::new("local", vec![text_reply("ok")]);
        agent.attach("small", provider);

        // A prompt calibrated just above the warning threshold but below the compaction point -
        // calibrated on the *request*, the tool declarations included: they travel with every
        // step, and a history alone would sit at the wrong place of the window.
        let budget = 20_000 - RESERVE_TOKENS;
        let declared = agent.estimated_request_tokens();
        // 88 %: the second step (a required call after the reply) counts the agent's own tools too.
        let target = (budget as f32 * 0.865) as u32;
        agent.session.push(Message::user("x".repeat(((target - declared) * 4) as usize)));

        let mut events = Vec::new();
        agent.turn("next", &mut |e| events.push(e)).await.unwrap();

        assert!(
            events.iter().any(|e| matches!(e, AgentEvent::ContextWarning { message, .. } if message.contains("context "))),
            "the user must be warned before compaction: {:?}",
            events.iter().filter(|e| matches!(e, AgentEvent::ContextWarning { .. })).collect::<Vec<_>>()
        );
        assert!(
            events.iter().any(|e| matches!(e, AgentEvent::ContextWarning { pct, .. } if (50..60).contains(pct))),
            "the share is of the whole window, as the status bar shows it (~10.6k of 20k), not of the budget"
        );
        assert!(
            !events.iter().any(|e| matches!(e, AgentEvent::Compaction { .. })),
            "and not compacted yet: {:?}", events.iter().filter(|e| matches!(e, AgentEvent::Compaction { .. })).collect::<Vec<_>>()
        );

        // A second turn while still above the threshold must NOT repeat the warning
        let (provider2, _) = ScriptedProvider::new("local", vec![text_reply("ok2")]);
        agent.attach("small", provider2);
        let mut events2 = Vec::new();
        agent.turn("again", &mut |e| events2.push(e)).await.unwrap();
        assert!(
            !events2.iter().any(|e| matches!(e, AgentEvent::ContextWarning { .. })),
            "the warning must not repeat on subsequent turns: {:?}",
            events2.iter().filter(|e| matches!(e, AgentEvent::ContextWarning { .. })).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn a_short_session_triggers_no_warning() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let (provider, _) = ScriptedProvider::new("cloud", vec![text_reply("ok")]);
        h.agent.attach("opus", provider);

        h.agent.turn("hello", &mut |e| h.events.push(e)).await.unwrap();
        assert!(
            !h.events.iter().any(|e| matches!(e, AgentEvent::Notice(t) if t.contains("context at"))),
            "warning for no reason would be noise"
        );
    }

    #[tokio::test]
    async fn local_compute_time_is_measured() {
        // A local model is free in money, not in seconds. Without this measurement, the status
        // bar would show "100% local" without ever saying what it costs.
        let (mut h, _keep) = harness(BudgetMode::Offline);
        let (local, _) = ScriptedProvider::new("local", vec![text_reply("answer")]);
        h.agent.attach("qwen-local", local);

        h.agent.turn("hi", &mut |e| h.events.push(e)).await.unwrap();

        let seconds = h.agent.session.ledger.total_local_seconds();
        assert!(seconds >= 0.0, "the time must be recorded, not left at zero by default");
        assert_eq!(h.agent.session.ledger.total_cost(), 0.0, "and stay free in money");

        match h.events.last().unwrap() {
            AgentEvent::TurnCompleted { local_seconds, local_share, .. } => {
                assert_eq!(*local_share, 1.0);
                assert!(*local_seconds >= 0.0);
            }
            other => panic!("unexpected last event: {other:?}"),
        }
    }

    #[tokio::test]
    async fn the_loop_runs_the_tools_then_goes_on() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        std::fs::write(h.agent.ctx.workspace.root().join("a.txt"), "content").unwrap();

        let (provider, seen) = ScriptedProvider::new(
            "cloud",
            vec![tool_call_reply("c1", "read", json!({"path": "a.txt"})), text_reply("the file says: content")],
        );
        h.agent.attach("opus", provider);

        h.agent
            .turn("read a.txt", &mut |event| h.events.push(event))
            .await
            .unwrap();

        assert!(h.events.iter().any(|e| matches!(e, AgentEvent::ToolStarted { name, .. } if name == "read")));
        assert!(h.events.iter().any(|e| matches!(e, AgentEvent::ToolFinished { is_error: false, .. })));
        assert!(h.events.contains(&AgentEvent::Text("the file says: content".into())));

        // The second call must contain the tool result, otherwise the model would answer
        // without having seen the file.
        let requests = seen.lock().unwrap();
        assert_eq!(requests.len(), 2);
        let last = requests[1].messages.last().unwrap();
        assert!(last.content.iter().any(|b| matches!(b, ContentBlock::ToolResult { .. })));
    }

    #[tokio::test]
    async fn a_user_refusal_goes_back_to_the_model_as_a_result() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(Workspace::new(dir.path()));
        let router = Router::new(vec![test_model("opus", Tier::Frontier, false)], BudgetMode::MaxQuality);
        let mut agent = Agent::new(router, Registry::with_builtins(), ctx, "sys", Arc::new(ReadOnly));
        agent.work_mode().set(WorkMode::Build);

        let (provider, seen) = ScriptedProvider::new(
            "cloud",
            vec![
                tool_call_reply("c1", "write", json!({"path": "a.txt", "content": "x"})),
                text_reply("understood, I will not write it"),
            ],
        );
        agent.attach("opus", provider);

        let mut events = Vec::new();
        agent.turn("write a.txt", &mut |e| events.push(e)).await.unwrap();

        assert!(events.iter().any(|e| matches!(e, AgentEvent::ToolDenied { name, .. } if name == "write")));
        assert!(!dir.path().join("a.txt").exists(), "the file must not have been written");

        let requests = seen.lock().unwrap();
        let tool_result = requests[1].messages.last().unwrap();
        match &tool_result.content[0] {
            ContentBlock::ToolResult { is_error, content, .. } => {
                assert!(is_error);
                assert!(content.contains("refused"), "the model must understand why");
            }
            other => panic!("unexpected block: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_forbidden_command_is_blocked_even_with_auto_approval() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let (provider, _) = ScriptedProvider::new(
            "cloud",
            vec![tool_call_reply("c1", "bash", json!({"command": "rm -rf /"})), text_reply("okay")],
        );
        h.agent.attach("opus", provider);

        h.agent.turn("clean up", &mut |e| h.events.push(e)).await.unwrap();

        assert!(
            h.events.iter().any(|e| matches!(e, AgentEvent::ToolDenied { name, .. } if name == "bash")),
            "automatic approval must not lift the ban"
        );
    }

    #[tokio::test]
    async fn delegation_uses_another_model_and_costs_nothing() {
        // The scenario from the specification: cloud orchestrator, local subagent.
        let (mut h, _keep) = harness(BudgetMode::SaveMaxTokens);

        let (cloud, _) = ScriptedProvider::new(
            "cloud",
            vec![
                tool_call_reply("c1", "task", json!({"task": "find the Rust files", "class": "search"})),
                text_reply("here is what the subagent found"),
            ],
        );
        let (local, seen_local) = ScriptedProvider::new("local", vec![text_reply("src/main.rs")]);
        h.agent.attach("opus", cloud);
        h.agent.attach("qwen-local", local);
        route_all_via_router(&mut h.agent);

        h.agent
            .turn("look for the Rust files", &mut |e| h.events.push(e))
            .await
            .unwrap();

        let delegated = h.events.iter().find_map(|e| match e {
            AgentEvent::Delegated { model, agent, .. } => Some((model.clone(), agent.clone())),
            _ => None,
        });
        assert_eq!(delegated, Some(("qwen-local".into(), "explorer".into())), "the old `class` parameter is still understood");

        // The subagent was indeed called, with a fresh context and not the full history.
        let requests = seen_local.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].messages.len(), 1);
        assert!(requests[0].system.contains("subagent"));

        // And part of the tokens cost nothing.
        assert!(h.agent.session.ledger.local_share() > 0.0);
    }

    #[tokio::test]
    async fn delegation_judges_the_window_on_the_task_not_the_session() {
        // A subagent starts from a fresh context. If the router applies the size of the
        // ongoing conversation to it, small-window models - the ones savings aim at - are
        // ruled out for a context they will never have to process.
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(Workspace::new(dir.path()));

        let mut large = test_model("large", Tier::Frontier, false);
        large.context_window = 200_000;
        let mut small = test_model("small-local", Tier::Small, true);
        small.context_window = 8_192;

        let router = Router::new(vec![large, small], BudgetMode::SaveMaxTokens);
        let mut agent = Agent::new(router, Registry::with_builtins(), ctx, "sys", Arc::new(AutoApprove));
        agent.work_mode().set(WorkMode::Build);

        // An already long session: 100,000 tokens of history.
        agent.session.push(Message::user("x".repeat(400_000)));

        let (cloud, _) = ScriptedProvider::new(
            "cloud",
            vec![
                tool_call_reply("c1", "task", json!({"task": "summarize this", "class": "summarize"})),
                text_reply("done"),
            ],
        );
        let (local, seen_local) = ScriptedProvider::new("local", vec![text_reply("short summary")]);
        agent.attach("large", cloud);
        agent.attach("small-local", local);
        route_all_via_router(&mut agent);

        let mut events = Vec::new();
        agent.turn("summarize", &mut |e| events.push(e)).await.unwrap();

        assert_eq!(
            seen_local.lock().unwrap().len(),
            1,
            "the small model must have been used despite the long session"
        );
        let delegated = events.iter().find_map(|e| match e {
            AgentEvent::Delegated { model, .. } => Some(model.clone()),
            _ => None,
        });
        assert_eq!(delegated, Some("small-local".into()));
    }

    #[tokio::test]
    async fn the_subagent_gets_fewer_tools_than_the_main_agent() {
        let (mut h, _keep) = harness(BudgetMode::SaveMaxTokens);
        let (cloud, _) = ScriptedProvider::new(
            "cloud",
            vec![tool_call_reply("c1", "task", json!({"task": "search", "agent": "explorer"})), text_reply("finished")],
        );
        let (local, seen_local) = ScriptedProvider::new("local", vec![text_reply("result")]);
        h.agent.attach("opus", cloud);
        h.agent.attach("qwen-local", local);
        route_all_via_router(&mut h.agent);

        h.agent.turn("search", &mut |e| h.events.push(e)).await.unwrap();

        let requests = seen_local.lock().unwrap();
        let names: Vec<_> = requests[0].tools.iter().map(|t| t.name.as_str()).collect();
        assert!(names.contains(&"read"));
        assert!(!names.contains(&"bash"), "a search subagent does not need a shell");
        assert!(!names.contains(&"task"), "a subagent does not delegate in turn");
    }

    #[tokio::test]
    async fn the_main_agent_is_offered_delegation() {
        let (mut h, _keep) = harness(BudgetMode::Balanced);
        let (provider, seen) = ScriptedProvider::new("cloud", vec![text_reply("ok")]);
        h.agent.attach("opus", provider);

        h.agent.turn("hello", &mut |e| h.events.push(e)).await.unwrap();

        let requests = seen.lock().unwrap();
        assert!(requests[0].tools.iter().any(|t| t.name == "task"));
    }

    #[tokio::test]
    async fn a_provider_outage_propagates_without_corrupting_the_session() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let (provider, _) = ScriptedProvider::new("cloud", vec![]); // empty script → error
        h.agent.attach("opus", provider);

        let result = h.agent.turn("hi", &mut |e| h.events.push(e)).await;
        assert!(result.is_err());
        // The user's message stays in the history: the turn can be relaunched.
        assert_eq!(h.agent.session.messages.len(), 1);
    }

    #[tokio::test]
    async fn a_model_without_provider_is_clearly_reported() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let err = h.agent.turn("hi", &mut |e| h.events.push(e)).await.unwrap_err();
        assert!(matches!(err, AgentError::NoProvider(_)));
    }

    /// Provider that fails a given number of times before succeeding.
    struct FlakyProvider {
        remaining_failures: Mutex<usize>,
        error: fn() -> ProviderError,
        attempts: Arc<Mutex<usize>>,
    }

    #[async_trait]
    impl Provider for FlakyProvider {
        fn name(&self) -> &str {
            "flaky"
        }

        async fn complete(&self, request: &Completion) -> Result<CompletionResponse, ProviderError> {
            if request.require_tool {
                return Ok(auto_done());
            }
            *self.attempts.lock().unwrap() += 1;
            let mut remaining = self.remaining_failures.lock().unwrap();
            if *remaining > 0 {
                *remaining -= 1;
                return Err((self.error)());
            }
            Ok(text_reply("at last"))
        }
    }

    #[tokio::test]
    async fn a_transient_failure_is_retried() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let attempts = Arc::new(Mutex::new(0));
        h.agent.attach(
            "opus",
            Arc::new(FlakyProvider {
                remaining_failures: Mutex::new(2),
                error: || ProviderError::Transport("connection lost".into()),
                attempts: Arc::clone(&attempts),
            }),
        );

        h.agent.turn("hi", &mut |e| h.events.push(e)).await.unwrap();

        assert_eq!(*attempts.lock().unwrap(), 3, "two failures then a success");
        assert!(h.events.iter().any(|e| matches!(e, AgentEvent::Retrying { .. })));
        assert!(h.events.contains(&AgentEvent::Text("at last".into())));
    }

    /// The local engine a script paused (`po hold`), and lifts at its last refusal.
    struct HeldEngine {
        held: Arc<std::sync::atomic::AtomicBool>,
        refusals: Mutex<usize>,
    }

    #[async_trait]
    impl Provider for HeldEngine {
        fn name(&self) -> &str {
            "held"
        }

        async fn complete(&self, request: &Completion) -> Result<CompletionResponse, ProviderError> {
            if request.require_tool {
                return Ok(auto_done());
            }
            let mut refusals = self.refusals.lock().unwrap();
            if *refusals > 0 {
                *refusals -= 1;
                if *refusals == 0 {
                    self.held.store(false, Ordering::Relaxed);
                }
                return Err(ProviderError::Transport("connection refused".into()));
            }
            Ok(text_reply("back"))
        }
    }

    struct HoldSenses(Arc<std::sync::atomic::AtomicBool>);

    #[async_trait]
    impl awareness::Senses for HoldSenses {
        fn interface(&self) -> awareness::Interface {
            awareness::Interface::Terminal
        }
        fn phone_connected(&self) -> bool {
            false
        }
        async fn other_models(&self, _own: &str) -> Vec<String> {
            Vec::new()
        }
        fn model_hold(&self, _endpoint: &str) -> Option<String> {
            self.0.load(Ordering::Relaxed).then(|| "ComfyUI video".to_owned())
        }
        fn engine_hold(&self) -> Option<String> {
            self.0.load(Ordering::Relaxed).then(|| "ComfyUI video".to_owned())
        }
    }

    #[tokio::test]
    async fn a_pack_session_waits_out_an_engine_hold_before_loading_any_model() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(Workspace::new(dir.path()));
        let mut builder_spec = test_model("builder-model", Tier::Strong, true);
        builder_spec.origin = Origin::Local { backend: "strata".into(), endpoint: "http://127.0.0.1:18090/v1".into() };
        let router = Router::new(vec![builder_spec.clone()], BudgetMode::Offline);
        let mut agent = Agent::new(router, Registry::with_builtins(), ctx, "system", Arc::new(AutoApprove));
        agent.work_mode().set(WorkMode::Build);
        let (builder, _) = ScriptedProvider::new("builder", vec![text_reply("ok after comfyui")]);
        agent.attach("builder-model", builder.clone());

        let held = Arc::new(std::sync::atomic::AtomicBool::new(true));
        agent.set_senses(Arc::new(HoldSenses(Arc::clone(&held))));

        struct HoldAwareSwitcher {
            held: Arc<std::sync::atomic::AtomicBool>,
            loaded_while_held: Arc<std::sync::atomic::AtomicBool>,
            spec: ModelSpec,
            provider: Arc<dyn Provider>,
        }
        #[async_trait]
        impl pack::Switcher for HoldAwareSwitcher {
            async fn ready(&self, model: &str) -> Result<pack::Switched, String> {
                if self.held.load(Ordering::Relaxed) {
                    self.loaded_while_held.store(true, Ordering::Relaxed);
                }
                Ok(pack::Switched {
                    id: model.to_owned(),
                    added: vec![(self.spec.clone(), Arc::clone(&self.provider))],
                    gone: Vec::new(),
                    how: pack::SwitchHow::Fresh,
                })
            }
            async fn how(&self, _model: &str) -> pack::SwitchHow {
                pack::SwitchHow::Fresh
            }
        }

        let loaded_while_held = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let switcher = Arc::new(HoldAwareSwitcher {
            held: Arc::clone(&held),
            loaded_while_held: Arc::clone(&loaded_while_held),
            spec: builder_spec,
            provider: builder as Arc<dyn Provider>,
        });
        agent.set_switcher(switcher);
        let pack = pack::Pack::new("Test", vec![pack::PackModel::local("builder-model")]);
        agent.set_pack(Some(pack));

        let mut events = Vec::new();
        let release = Arc::clone(&held);
        agent
            .turn("hello", &mut |e| {
                if matches!(e, AgentEvent::ModelHeld { .. }) {
                    release.store(false, Ordering::Relaxed);
                }
                events.push(e);
            })
            .await
            .unwrap();

        assert!(!loaded_while_held.load(Ordering::Relaxed), "switcher must not load a model while hold is active");
        assert!(events.iter().any(|e| matches!(e, AgentEvent::ModelHeld { reason, .. } if reason == "ComfyUI video")));
        assert!(events.iter().any(|e| matches!(e, AgentEvent::ModelBack { .. })));
        assert!(events.contains(&AgentEvent::Text("ok after comfyui".into())));
    }

    /// A script stopped the local engine on purpose: refused calls - more than a transient
    /// failure is allowed - do not fail the turn; it says so once, waits, and goes on when the
    /// engine is back, the model told why.
    #[tokio::test]
    async fn a_local_engine_paused_by_a_script_is_waited_for_instead_of_failing_the_turn() {
        let (mut h, _keep) = harness(BudgetMode::Offline);
        let held = Arc::new(std::sync::atomic::AtomicBool::new(true));
        h.agent.set_senses(Arc::new(HoldSenses(Arc::clone(&held))));
        h.agent.attach("qwen-local", Arc::new(HeldEngine { held: Arc::clone(&held), refusals: Mutex::new(MAX_ATTEMPTS + 1) }));

        h.agent.turn("hi", &mut |e| h.events.push(e)).await.unwrap();

        assert!(h.events.contains(&AgentEvent::Text("back".into())));
        let held = h.events.iter().filter(|e| matches!(e, AgentEvent::ModelHeld { reason, .. } if reason == "ComfyUI video")).count();
        assert_eq!(held, 1, "said once");
        assert!(h.events.iter().any(|e| matches!(e, AgentEvent::ModelBack { .. })), "and that it is back");
        assert!(!h.events.iter().any(|e| matches!(e, AgentEvent::ModelDisabled { .. })), "the model is not set aside");
        let told = h.agent.session.messages.iter().flat_map(|m| &m.content).any(|b| matches!(b, ContentBlock::Text { text, .. } if text.contains("stopped by a script (ComfyUI video)") && text.contains("is back now") && text.contains("outdated")));
        assert!(told, "back, the model is told what happened and that it may be outdated");
    }

    #[tokio::test]
    async fn a_rejected_key_sets_the_model_aside_and_switches() {
        // The scenario that matters for a multi-source fleet: the top model is unusable, the
        // session must carry on with another.
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.attach(
            "opus",
            Arc::new(FlakyProvider {
                remaining_failures: Mutex::new(usize::MAX),
                error: || ProviderError::Unauthorized { provider: "cloud".into() },
                attempts: Arc::new(Mutex::new(0)),
            }),
        );
        let (local, _) = ScriptedProvider::new("local", vec![text_reply("taken over by the relay")]);
        h.agent.attach("qwen-local", local);

        h.agent.turn("hi", &mut |e| h.events.push(e)).await.unwrap();

        assert!(
            h.events.iter().any(|e| matches!(e, AgentEvent::ModelDisabled { .. })),
            "the user must see which model was set aside"
        );
        assert!(h.events.contains(&AgentEvent::Text("taken over by the relay".into())));
        assert!(h.agent.router().is_disabled("opus"));
    }

    #[tokio::test]
    async fn a_fatal_error_is_not_retried() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let attempts = Arc::new(Mutex::new(0));
        h.agent.attach(
            "opus",
            Arc::new(FlakyProvider {
                remaining_failures: Mutex::new(usize::MAX),
                error: || ProviderError::Unauthorized { provider: "cloud".into() },
                attempts: Arc::clone(&attempts),
            }),
        );
        let (local, _) = ScriptedProvider::new("local", vec![text_reply("relay")]);
        h.agent.attach("qwen-local", local);

        h.agent.turn("hi", &mut |e| h.events.push(e)).await.unwrap();
        assert_eq!(*attempts.lock().unwrap(), 1, "insisting on a rejected key is useless");
    }

    #[tokio::test]
    async fn a_fully_down_fleet_eventually_gives_up() {
        // Without a bound, the loop would spin forever on dead models.
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        for id in ["opus", "qwen-local"] {
            h.agent.attach(
                id,
                Arc::new(FlakyProvider {
                    remaining_failures: Mutex::new(usize::MAX),
                    error: || ProviderError::Unauthorized { provider: "x".into() },
                    attempts: Arc::new(Mutex::new(0)),
                }),
            );
        }
        let result = h.agent.turn("hi", &mut |e| h.events.push(e)).await;
        assert!(matches!(result, Err(AgentError::NoModel(_))));
    }

    #[test]
    fn the_fallback_summary_bounds_its_size() {
        let long = "conversation line\n".repeat(1000);
        let summary = summarize(&long);
        assert!(summary.len() < 2200);
        assert!(summary.starts_with("[start truncated]"));
    }

    #[test]
    fn the_fallback_summary_does_not_split_a_character() {
        let long = "é".repeat(5000);
        assert!(!summarize(&long).is_empty(), "must not panic on multibyte UTF-8");
    }

    #[test]
    fn calls_are_summarized_readably() {
        assert_eq!(summarize_call("bash", &json!({"command": "ls -la"})), "ls -la");
        assert_eq!(summarize_call("read", &json!({"path": "src/main.rs"})), "src/main.rs");
        assert_eq!(summarize_call("grep", &json!({"pattern": "fn main"})), "fn main");
    }

    #[test]
    fn progress_lines_are_recognized_and_removed_from_the_result() {
        assert_eq!(progress_line("En cours : je lis src/main.rs"), Some("je lis src/main.rs"));
        assert_eq!(progress_line("**En cours :** trois fichiers seen"), Some("trois fichiers seen"));
        assert_eq!(progress_line("En coursive"), None);
        assert_eq!(progress_line("Progress: reading src/main.rs"), Some("reading src/main.rs"));
        assert_eq!(progress_line("**Progress:** three files seen"), Some("three files seen"));
        assert_eq!(progress_line("> - progress : done"), Some("done"));
        assert_eq!(progress_line("Progressing well"), None);
        assert_eq!(progress_line("Progress:"), None);
        assert_eq!(without_progress_lines("Progress: reading\nResult: nothing"), "Result: nothing");
        assert_eq!(without_progress_lines("En cours : je lis\nRésultat : rien"), "Résultat : rien");
    }

    #[test]
    fn a_title_is_stripped_of_its_ornaments() {
        assert_eq!(clean_title("« Refonte de l'affichage ».\n"), Some("Refonte de l'affichage".into()));
        assert_eq!(clean_title("\n**Titre : Sous-agents en parallèle**"), Some("Sous-agents en parallèle".into()));
        assert_eq!(clean_title("   \n "), None);
    }

    #[test]
    fn an_unknown_task_class_does_not_block_delegation() {
        assert_eq!(legacy_role("invented"), "explorer");
        assert_eq!(legacy_role("review"), "reviewer");
        assert_eq!(legacy_role("edit"), "builder");
    }

    #[test]
    fn speeds_are_computed_over_the_right_intervals() {
        let usage = Usage { input_tokens: 400, output_tokens: 100, cache_read_tokens: 5000, cache_write_tokens: 0 };
        let stats = CallStats::measure(2.0, 4.0, &usage);
        assert_eq!(stats.ttft, 2.0);
        assert_eq!(stats.generation_tok_s, 25.0, "100 tokens in 4 s");
        assert_eq!(stats.prefill_tok_s, 200.0, "400 tokens read in 2 s, the cache is not counted");
        assert_eq!(stats.cached_tokens, 5000);
        po_i18n::set_lang(po_i18n::Lang::En);
        let line = stats.summary().unwrap();
        assert!(line.contains("25.0 tok/s") && line.contains("5000 tokens cached"), "{line}");
    }

    #[test]
    fn a_tiny_response_produces_no_speed() {
        let usage = Usage { input_tokens: 10, output_tokens: 3, ..Default::default() };
        assert!(CallStats::measure(0.5, 0.1, &usage).summary().is_none());
    }

    #[test]
    fn verdicts_are_counted_even_when_formatted() {
        let report = "I checked.\n- OK: the tests pass\n* `ÉCHEC: the docs - out of date`\nOK : compiles\nanother line";
        let (ok, failures) = count_verdicts(report);
        assert_eq!(ok, 2);
        assert_eq!(failures, vec!["the docs - out of date".to_owned()]);
        assert_eq!(count_verdicts("nothing formatted"), (0, vec![]));
        assert_eq!(count_verdicts("- OK: build\nFAIL: docs - outdated"), (1, vec!["docs - outdated".to_owned()]));
    }

    #[test]
    fn the_prompt_numbers_each_criterion() {
        let prompt = verification_prompt(&["compiles".into(), "tests green".into()]);
        assert!(prompt.contains("1. compiles") && prompt.contains("2. tests green"));
        assert!(prompt.contains("OK: <criterion>") && prompt.contains("FAIL: <criterion>"));
    }

    #[tokio::test]
    async fn a_cut_response_is_resumed_automatically() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let mut cut_reply = text_reply("one, two, thr");
        cut_reply.stop_reason = StopReason::MaxTokens;
        let (provider, seen) = ScriptedProvider::new("cloud", vec![cut_reply, text_reply("ee, four")]);
        h.agent.attach("opus", provider);

        h.agent.turn("count", &mut |event| h.events.push(event)).await.unwrap();

        assert_eq!(seen.lock().unwrap().len(), 2, "one resume, no more");
        assert!(h.events.iter().any(|e| matches!(e, AgentEvent::Notice(n) if n.contains("automatic resume"))));
        let last_message = seen.lock().unwrap()[1].messages.last().unwrap().visible_text();
        assert!(last_message.contains("cut off"), "{last_message}");
    }

    #[tokio::test]
    async fn a_turn_cut_for_good_still_gives_the_user_a_last_word() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        // The model is cut inside its call every time: after the resumes run out, the turn ends.
        let replies: Vec<_> = (0..5).map(|_| cut_call_reply("w1", "write", r#"{"path":"x.txt","content":"aaa"#)).collect();
        let (provider, _) = ScriptedProvider::new("cloud", replies);
        h.agent.attach("opus", provider);
        h.agent.turn("write x.txt", &mut |e| h.events.push(e)).await.unwrap();
        assert!(
            h.events.iter().any(|e| matches!(e, AgentEvent::Notice(t) if t.contains("without having finished"))),
            "the turn must not end in silence: {:?}",
            h.events.iter().filter(|e| matches!(e, AgentEvent::Notice(_))).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn a_turn_that_answers_does_not_add_a_last_word() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let (provider, _) = ScriptedProvider::new("cloud", vec![text_reply("Here is the answer.")]);
        h.agent.attach("opus", provider);
        h.agent.turn("a question", &mut |e| h.events.push(e)).await.unwrap();
        assert!(
            !h.events.iter().any(|e| matches!(e, AgentEvent::Notice(t) if t.contains("without having finished"))),
            "a real answer is enough, no last-resort word"
        );
    }

    #[tokio::test]
    async fn resumes_are_bounded() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let cut_replies: Vec<_> = (0..5)
            .map(|_| {
                let mut r = text_reply("…");
                r.stop_reason = StopReason::MaxTokens;
                r
            })
            .collect();
        let (provider, seen) = ScriptedProvider::new("cloud", cut_replies);
        h.agent.attach("opus", provider);
        h.agent.turn("count", &mut |event| h.events.push(event)).await.unwrap();
        assert_eq!(seen.lock().unwrap().len(), 1 + MAX_CONTINUATIONS);
    }

    /// The bound is on cuts in a row: cuts separated by steps that came back whole each get
    /// their resume, and the turn goes on to its answer (before, two cuts anywhere in a long
    /// turn ended it and the user had to type "continue").
    #[tokio::test]
    async fn cuts_apart_from_each_other_do_not_end_the_turn() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let cut = || {
            let mut r = text_reply("…");
            r.stop_reason = StopReason::MaxTokens;
            r
        };
        let mut replies = Vec::new();
        for i in 0..4 {
            replies.push(cut());
            replies.push(tool_call_reply(&format!("c{i}"), "no_such_tool", json!({})));
        }
        replies.push(text_reply("done"));
        let (provider, seen) = ScriptedProvider::new("cloud", replies);
        h.agent.attach("opus", provider);
        h.agent.turn("work", &mut |e| h.events.push(e)).await.unwrap();
        assert_eq!(seen.lock().unwrap().len(), 9, "every reply was asked for, the answer included");
        assert!(!h.events.iter().any(|e| matches!(e, AgentEvent::Notice(t) if t.contains("without having finished"))));
    }

    /// A reply cut *inside* a call: the call stands there with half a JSON. It is not a finished
    /// answer, and it must not end the turn - that is what made Po think for a whole window, then
    /// hand back with a call left without its result, the user typing "continue".
    fn cut_call_reply(id: &str, name: &str, partial: &str) -> CompletionResponse {
        let mut reply = tool_call_reply(id, name, po_core::tool::parse_tool_arguments(partial));
        reply.stop_reason = StopReason::MaxTokens;
        reply
    }

    #[tokio::test]
    async fn a_cut_reply_holding_a_half_written_call_is_answered_and_the_turn_goes_on() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let (provider, seen) = ScriptedProvider::new(
            "cloud",
            vec![cut_call_reply("w1", "write", r#"{"path": "x.txt", "content": "once upon a"#), text_reply("written at last")],
        );
        h.agent.attach("opus", provider);

        h.agent.turn("write x.txt", &mut |e| h.events.push(e)).await.unwrap();

        assert_eq!(seen.lock().unwrap().len(), 2, "the turn did not stop on the half-written call");
        assert!(
            h.events.iter().any(|e| matches!(e, AgentEvent::Notice(t) if t.contains("automatic resume"))),
            "the cut is said out loud: {:?}",
            h.events
        );
        let seen = seen.lock().unwrap();
        // The last thing the second request holds is the call's result: no orphan call left in
        // the history, and the model is told nothing ran.
        let last = seen[1].messages.last().unwrap();
        assert!(
            matches!(&last.content[0], ContentBlock::ToolResult { is_error: true, content, .. } if content.contains("not valid JSON")),
            "{:?}",
            last.content
        );
        assert!(!h._dir.path().join("x.txt").exists(), "a call whose arguments are cut runs nothing");
    }

    #[tokio::test]
    async fn a_cut_reply_holding_a_complete_call_runs_it() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        // The limit was reached after the call was fully written: it is a call like any other.
        let mut call = write_call();
        call.stop_reason = StopReason::MaxTokens;
        let (provider, seen) = ScriptedProvider::new("cloud", vec![call, text_reply("done")]);
        h.agent.attach("opus", provider);

        h.agent.turn("write x.txt", &mut |e| h.events.push(e)).await.unwrap();

        assert_eq!(std::fs::read_to_string(h._dir.path().join("x.txt")).unwrap(), "content");
        let seen = seen.lock().unwrap();
        assert!(matches!(&seen[1].messages.last().unwrap().content[0], ContentBlock::ToolResult { is_error: false, .. }));
    }

    #[tokio::test]
    async fn a_cut_reply_holding_a_call_is_still_bounded() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let cut: Vec<CompletionResponse> = (0..6)
            .map(|i| cut_call_reply(&format!("w{i}"), "write", r#"{"path": "x.txt", "content": "once upon a"#))
            .collect();
        let (provider, seen) = ScriptedProvider::new("cloud", cut);
        h.agent.attach("opus", provider);

        h.agent.turn("write x.txt", &mut |e| h.events.push(e)).await.unwrap();

        assert_eq!(seen.lock().unwrap().len(), 1 + MAX_CONTINUATIONS, "the resumes stay bounded");
        assert!(h.events.iter().any(|e| matches!(e, AgentEvent::Notice(t) if t.contains("still cut"))), "and the stop is said");
        // Every call handed out a result: the history never keeps a call without one.
        for request in seen.lock().unwrap().iter().skip(1) {
            let last = request.messages.last().unwrap();
            assert!(matches!(&last.content[0], ContentBlock::ToolResult { .. }), "{:?}", last.content);
        }
    }

    /// Two local servers: the orchestrator on one, a small model on the other.
    fn two_servers(mode: BudgetMode) -> (Harness, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(Workspace::new(dir.path()));
        let mut large = test_model("strata", Tier::Strong, true);
        large.origin = Origin::Local { backend: "strata".into(), endpoint: "http://127.0.0.1:8080/v1".into() };
        let mut small = test_model("qwen-0.8b", Tier::Small, true);
        small.origin = Origin::Local { backend: "llama.cpp".into(), endpoint: "http://127.0.0.1:18080/v1".into() };
        let router = Router::new(vec![large, small], mode);
        let mut agent = Agent::new(router, Registry::with_builtins(), ctx, "system", Arc::new(AutoApprove));
        agent.work_mode().set(WorkMode::Build);
        route_all_via_router(&mut agent);
        let holder = tempfile::tempdir().unwrap();
        (Harness { _dir: dir, agent, events: Vec::new() }, holder)
    }

    /// Starts the models of a pack for the tests: one served at a time, as on a single card.
    struct OneAtATime {
        models: Vec<(ModelSpec, Arc<dyn Provider>)>,
        served: Mutex<String>,
        asked: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl pack::Switcher for OneAtATime {
        async fn ready(&self, model: &str) -> Result<pack::Switched, String> {
            self.asked.lock().unwrap().push(model.to_owned());
            let mut served = self.served.lock().unwrap();
            if *served == model {
                return Ok(pack::Switched { id: model.to_owned(), added: Vec::new(), gone: Vec::new(), how: pack::SwitchHow::Already });
            }
            let (spec, provider) = self.models.iter().find(|(m, _)| m.id == model).cloned().ok_or("unknown")?;
            let gone = std::mem::replace(&mut *served, model.to_owned());
            Ok(pack::Switched { id: model.to_owned(), added: vec![(spec, provider)], gone: vec![gone], how: pack::SwitchHow::Replaced })
        }

        async fn how(&self, model: &str) -> pack::SwitchHow {
            if *self.served.lock().unwrap() == model { pack::SwitchHow::Already } else { pack::SwitchHow::Replaced }
        }
    }

    #[tokio::test]
    async fn a_pack_gives_the_review_to_its_reviewer_and_takes_the_builder_back_after() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(Workspace::new(dir.path()));
        let local = |id: &str, port: u16| {
            let mut m = test_model(id, Tier::Strong, true);
            m.origin = Origin::Local { backend: "llama.cpp".into(), endpoint: format!("http://127.0.0.1:{port}/v1") };
            m
        };
        let (builder_spec, reviewer_spec) = (local("builder-model", 18101), local("reviewer-model", 18102));
        // Only the builder is served when the session opens.
        let router = Router::new(vec![builder_spec.clone()], BudgetMode::Offline);
        let mut agent = Agent::new(router, Registry::with_builtins(), ctx, "system", Arc::new(AutoApprove));
        agent.work_mode().set(WorkMode::Build);
        let (builder, seen_builder) = ScriptedProvider::new(
            "builder",
            vec![tool_call_reply("c1", "task", json!({"task": "review the change", "agent": "reviewer"})), text_reply("done after review")],
        );
        let (reviewer, seen_reviewer) = ScriptedProvider::new("reviewer", vec![text_reply("looks fine")]);
        agent.attach("builder-model", builder.clone());
        let switcher = Arc::new(OneAtATime {
            models: vec![(builder_spec, builder as Arc<dyn Provider>), (reviewer_spec, reviewer as Arc<dyn Provider>)],
            served: Mutex::new("builder-model".into()),
            asked: Mutex::new(Vec::new()),
        });
        agent.set_switcher(switcher.clone());
        let mut code_review = pack::Pack::new("Code + review", vec![pack::PackModel::local("builder-model"), pack::PackModel::local("reviewer-model")]);
        code_review.roles.insert(pack::Role::Review, "reviewer-model".into());
        agent.set_pack(Some(code_review));

        let mut events = Vec::new();
        agent.turn("change it", &mut |e| events.push(e)).await.unwrap();

        assert_eq!(seen_reviewer.lock().unwrap().len(), 1, "the review went to the pack's reviewer");
        assert_eq!(seen_builder.lock().unwrap().len(), 2, "the turn itself stayed with the builder");
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Delegated { model, agent, background: false, .. } if model == "reviewer-model" && agent == "reviewer")));
        let switches: Vec<(pack::Role, String, bool)> = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::PackSwitch { role, model, stage } => Some((*role, model.clone(), matches!(stage, pack::SwitchStage::Ready { .. }))),
                _ => None,
            })
            .collect();
        assert_eq!(
            switches,
            vec![
                (pack::Role::Review, "reviewer-model".to_owned(), false),
                (pack::Role::Review, "reviewer-model".to_owned(), true),
                (pack::Role::Build, "builder-model".to_owned(), false),
                (pack::Role::Build, "builder-model".to_owned(), true),
            ],
            "said as it happens: to the reviewer, then back to the builder"
        );
        assert_eq!(*switcher.served.lock().unwrap(), "builder-model");
    }

    /// The first model of a replay, as the user would use the desk meanwhile: once at work, it
    /// has `other-model` picked and the replay started.
    struct TakesTheOfferUp(Arc<ScriptedProvider>);

    #[async_trait]
    impl Provider for TakesTheOfferUp {
        fn name(&self) -> &str {
            self.0.name()
        }

        async fn complete(&self, request: &Completion) -> Result<CompletionResponse, ProviderError> {
            let desk = replay::desk();
            if desk.offer().is_some_and(|o| o.picked.is_empty()) {
                desk.toggle("other-model").unwrap();
                desk.decide(replay::Verdict::Go).unwrap();
            }
            self.0.complete(request).await
        }
    }

    /// A task a pack's model did, done again by another model in its own copy of the project: the
    /// user keeps the replay, whose files replace the first run's, and the session goes on with it.
    #[tokio::test]
    async fn a_task_replayed_by_another_model_hands_over_the_result_kept() {
        reliability::test_book();
        po_i18n::set_lang(po_i18n::Lang::En);
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("keep.txt"), "untouched\n").unwrap();
        let ctx = ToolContext::new(Workspace::new(&ws));
        let local = |id: &str, port: u16| {
            let mut m = test_model(id, Tier::Strong, true);
            m.origin = Origin::Local { backend: "llama.cpp".into(), endpoint: format!("http://127.0.0.1:{port}/v1") };
            m
        };
        let (builder_spec, tester_spec, other_spec) = (local("builder-model", 18201), local("tester-model", 18202), local("other-model", 18203));
        let router = Router::new(vec![builder_spec.clone()], BudgetMode::Offline);
        let mut agent = Agent::new(router, Registry::with_builtins(), ctx, "system", Arc::new(AutoApprove));
        agent.work_mode().set(WorkMode::Bypass);
        let (builder, seen_builder) = ScriptedProvider::new(
            "builder",
            vec![tool_call_reply("c1", "task", json!({"task": "check it", "agent": "verifier", "background": true})), text_reply("all done")],
        );
        let (tester, _) = ScriptedProvider::new(
            "tester",
            vec![tool_call_reply("w1", "write", json!({"path": "out.txt", "content": "first\n"})), text_reply("first run done")],
        );
        let (other, _) = ScriptedProvider::new(
            "other",
            vec![tool_call_reply("w2", "write", json!({"path": "out.txt", "content": "replayed\n"})), text_reply("replay done")],
        );
        agent.attach("builder-model", builder.clone());
        agent.set_switcher(Arc::new(OneAtATime {
            models: vec![
                (builder_spec, builder as Arc<dyn Provider>),
                (tester_spec, Arc::new(TakesTheOfferUp(tester)) as Arc<dyn Provider>),
                (other_spec, other as Arc<dyn Provider>),
            ],
            served: Mutex::new("builder-model".into()),
            asked: Mutex::new(Vec::new()),
        }));
        let mut pack = pack::Pack::new("p", vec![pack::PackModel::local("builder-model"), pack::PackModel::local("tester-model"), pack::PackModel::local("other-model")]);
        pack.roles.insert(pack::Role::Test, "tester-model".into());
        agent.set_pack(Some(pack));
        let replays = dir.path().join("replays");
        agent.set_replay_root(&replays);
        // The comparison: the first run, then the replay - which the user keeps.
        agent.set_asker(Arc::new(Answers(question::Answer::Choice(1))));

        let mut events = Vec::new();
        agent.turn("change it", &mut |e| events.push(e)).await.unwrap();

        assert_eq!(std::fs::read_to_string(ws.join("out.txt")).unwrap(), "replayed\n", "the result kept is in the project");
        assert_eq!(std::fs::read_to_string(ws.join("keep.txt")).unwrap(), "untouched\n");
        let handed = &seen_builder.lock().unwrap()[1];
        let told = handed.messages.iter().flat_map(|m| &m.content).any(|b| matches!(b, ContentBlock::ToolResult { content, .. } if content.contains("kept the result of other-model") && content.contains("replay done")));
        assert!(told, "the session goes on with the replay's result");
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Asked { .. })), "the user compared");
        assert!(replay::desk().offer().is_none(), "settled, the offer is gone");
        assert!(std::fs::read_dir(&replays).map_or(true, |mut d| d.next().is_none()), "and the copies with it");
        // The user's choice counts: the result kept won, the first lost; both runs are counted.
        let book = reliability::load();
        let test = |model: &str| book.get(model).and_then(|m| m.roles.get("test")).cloned().unwrap_or_default();
        assert!(test("other-model").wins >= 1 && test("other-model").runs >= 1, "{:?}", test("other-model"));
        assert!(test("tester-model").losses >= 1 && test("tester-model").runs >= 1, "{:?}", test("tester-model"));
    }

    /// Choosing a pack whose model already runs stops nothing, even when auto mode would give the
    /// turn's role to another of its models (2026-12-13: planning, scored better by the other,
    /// unloaded the one the user had just started).
    #[tokio::test]
    async fn a_pack_chosen_takes_its_model_that_runs_already() {
        reliability::test_book();
        po_i18n::set_lang(po_i18n::Lang::En);
        for _ in 0..20 {
            reliability::record_run("kept-planner", pack::Role::Plan, true, 0, 0);
        }
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(Workspace::new(dir.path()));
        let local = |id: &str, port: u16| {
            let mut m = test_model(id, Tier::Strong, true);
            m.origin = Origin::Local { backend: "llama.cpp".into(), endpoint: format!("http://127.0.0.1:{port}/v1") };
            m
        };
        let (running, better) = (local("kept-running", 18401), local("kept-planner", 18402));
        let router = Router::new(vec![running.clone()], BudgetMode::Offline);
        let mut agent = Agent::new(router, Registry::with_builtins(), ctx, "system", Arc::new(AutoApprove));
        agent.work_mode().set(WorkMode::Plan);
        let (first, seen) = ScriptedProvider::new("running", vec![text_reply("planned")]);
        let (other, seen_other) = ScriptedProvider::new("planner", vec![text_reply("no")]);
        agent.attach("kept-running", first.clone());
        let switcher = Arc::new(OneAtATime {
            models: vec![(running, first as Arc<dyn Provider>), (better, other as Arc<dyn Provider>)],
            served: Mutex::new("kept-running".into()),
            asked: Mutex::new(Vec::new()),
        });
        agent.set_switcher(switcher.clone());
        let mut pack = pack::Pack::new("p", vec![pack::PackModel::local("kept-running"), pack::PackModel::local("kept-planner")]);
        pack.auto = true;
        agent.set_pack(Some(pack.clone()));
        assert_eq!(agent.ready_pack(&mut |_| {}).await.as_deref(), Some("kept-running"));
        assert_eq!(agent.session_model().unwrap().id, "kept-running");
        agent.set_pack(Some(pack.clone()));
        let mut events = Vec::new();
        agent.turn("plan it", &mut |e| events.push(e)).await.unwrap();
        assert_eq!((seen.lock().unwrap().len(), seen_other.lock().unwrap().len()), (1, 0), "nothing was loaded over it");
        assert_eq!(*switcher.served.lock().unwrap(), "kept-running");
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Notice(n) if n.contains("kept-planner"))), "and it is said");

        // A role the user gave to another model: choosing the pack still stops nothing.
        pack.auto = false;
        pack.roles.insert(pack::Role::Plan, "kept-planner".into());
        agent.set_pack(Some(pack));
        assert_eq!(agent.ready_pack(&mut |_| {}).await.as_deref(), Some("kept-running"));
    }

    /// A pack in auto mode: the review goes to the pack's model that did clearly better at it,
    /// though the pack sets none for it - and the session is told why.
    #[tokio::test]
    async fn a_pack_in_auto_mode_gives_a_role_to_the_model_that_did_best() {
        reliability::test_book();
        po_i18n::set_lang(po_i18n::Lang::En);
        for ok in (0..20).map(|i| i % 2 == 0) {
            reliability::record_run("auto-builder", pack::Role::Review, ok, 0, 0);
            reliability::record_run("auto-reviewer", pack::Role::Review, true, 0, 0);
        }
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(Workspace::new(dir.path()));
        let local = |id: &str, port: u16| {
            let mut m = test_model(id, Tier::Strong, true);
            m.origin = Origin::Local { backend: "llama.cpp".into(), endpoint: format!("http://127.0.0.1:{port}/v1") };
            m
        };
        let (builder_spec, reviewer_spec) = (local("auto-builder", 18301), local("auto-reviewer", 18302));
        let router = Router::new(vec![builder_spec.clone()], BudgetMode::Offline);
        let mut agent = Agent::new(router, Registry::with_builtins(), ctx, "system", Arc::new(AutoApprove));
        agent.work_mode().set(WorkMode::Build);
        let (builder, _) = ScriptedProvider::new(
            "builder",
            vec![tool_call_reply("c1", "task", json!({"task": "review the change", "agent": "reviewer"})), text_reply("done")],
        );
        let (reviewer, seen_reviewer) = ScriptedProvider::new("reviewer", vec![text_reply("looks fine")]);
        agent.attach("auto-builder", builder.clone());
        agent.set_switcher(Arc::new(OneAtATime {
            models: vec![(builder_spec, builder as Arc<dyn Provider>), (reviewer_spec, reviewer as Arc<dyn Provider>)],
            served: Mutex::new("auto-builder".into()),
            asked: Mutex::new(Vec::new()),
        }));
        let mut pack = pack::Pack::new("p", vec![pack::PackModel::local("auto-builder"), pack::PackModel::local("auto-reviewer")]);
        pack.auto = true;
        agent.set_pack(Some(pack));

        let mut events = Vec::new();
        agent.turn("change it", &mut |e| events.push(e)).await.unwrap();

        assert_eq!(seen_reviewer.lock().unwrap().len(), 1, "the review went to the model that did best at it");
        let said = events.iter().any(|e| matches!(e, AgentEvent::Notice(n) if n.contains("auto: review → auto-reviewer")));
        assert!(said, "the choice is said: {events:?}");
    }

    #[tokio::test]
    async fn a_pack_model_that_cannot_start_leaves_the_work_to_the_models_served() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(Workspace::new(dir.path()));
        let mut builder_spec = test_model("builder-model", Tier::Strong, true);
        builder_spec.origin = Origin::Local { backend: "llama.cpp".into(), endpoint: "http://127.0.0.1:18101/v1".into() };
        let router = Router::new(vec![builder_spec.clone()], BudgetMode::Offline);
        let mut agent = Agent::new(router, Registry::with_builtins(), ctx, "system", Arc::new(AutoApprove));
        agent.work_mode().set(WorkMode::Build);
        let (builder, seen_builder) = ScriptedProvider::new(
            "builder",
            vec![tool_call_reply("c1", "task", json!({"task": "review", "agent": "reviewer"})), text_reply("nothing"), text_reply("done")],
        );
        agent.attach("builder-model", builder.clone());
        // The reviewer is unknown to the switcher: it cannot start.
        agent.set_switcher(Arc::new(OneAtATime {
            models: vec![(builder_spec, builder as Arc<dyn Provider>)],
            served: Mutex::new("builder-model".into()),
            asked: Mutex::new(Vec::new()),
        }));
        let mut pack = pack::Pack::new("p", vec![pack::PackModel::local("builder-model"), pack::PackModel::local("missing")]);
        pack.roles.insert(pack::Role::Review, "missing".into());
        agent.set_pack(Some(pack));
        let mut events = Vec::new();
        agent.turn("change it", &mut |e| events.push(e)).await.unwrap();
        assert_eq!(seen_builder.lock().unwrap().len(), 3, "the review ran on the builder instead");
        assert!(events.iter().any(|e| matches!(e, AgentEvent::PackSwitch { stage: pack::SwitchStage::Failed { instead, .. }, .. } if instead == "builder-model")));
    }

    #[tokio::test]
    async fn the_subagent_avoids_the_orchestrators_server() {
        let (mut h, _keep) = two_servers(BudgetMode::Offline);
        let (orchestrator, _) = ScriptedProvider::new(
            "strata",
            vec![tool_call_reply("c1", "task", json!({"task": "summarize this text", "class": "summarize"})), text_reply("finished")],
        );
        let (small, seen) = ScriptedProvider::new("small", vec![text_reply("summary")]);
        h.agent.attach("strata", orchestrator);
        h.agent.attach("qwen-0.8b", small);
        h.agent.turn("search", &mut |e| h.events.push(e)).await.unwrap();
        assert_eq!(seen.lock().unwrap().len(), 1, "the search goes to the other server");
        assert!(h.events.iter().any(|e| matches!(e, AgentEvent::Delegated { model, .. } if model == "qwen-0.8b")));
    }

    #[tokio::test]
    async fn a_too_demanding_task_stays_on_the_capable_server() {
        let (mut h, _keep) = two_servers(BudgetMode::Offline);
        let (orchestrator, seen_orchestrator) = ScriptedProvider::new(
            "strata",
            vec![
                tool_call_reply("c1", "task", json!({"task": "modify main.rs", "class": "edit"})),
                text_reply("main.rs modified"),
                text_reply("finished"),
            ],
        );
        let (small, seen_small) = ScriptedProvider::new("small", vec![]);
        h.agent.attach("strata", orchestrator);
        h.agent.attach("qwen-0.8b", small);
        h.agent.turn("edit", &mut |e| h.events.push(e)).await.unwrap();
        assert!(seen_small.lock().unwrap().is_empty(), "the quality floor is never crossed");
        // The builder runs on the capable server, the session's: three calls.
        assert_eq!(seen_orchestrator.lock().unwrap().len(), 3);
        assert!(h.events.iter().any(|e| matches!(e, AgentEvent::Delegated { model, agent, .. } if model == "strata" && agent == "builder")));
    }

    #[tokio::test]
    async fn by_default_the_subagent_uses_the_session_model() {
        let (mut h, _keep) = harness(BudgetMode::SaveMaxTokens);
        let (cloud, seen_cloud) = ScriptedProvider::new(
            "cloud",
            vec![
                tool_call_reply("c1", "task", json!({"task": "reread lib.rs", "agent": "reviewer"})),
                text_reply("nothing to report"),
                text_reply("reread"),
            ],
        );
        let (local, seen_local) = ScriptedProvider::new("local", vec![]);
        h.agent.attach("opus", cloud);
        h.agent.attach("qwen-local", local);
        h.agent.turn("reread", &mut |e| h.events.push(e)).await.unwrap();
        assert!(seen_local.lock().unwrap().is_empty());
        let seen = seen_cloud.lock().unwrap();
        assert_eq!(seen.len(), 3);
        // Same server: same system prompt and tools as the main agent, so the server reuses
        // this prefix from its cache; the role arrives in the first message.
        assert_eq!(seen[1].system, seen[0].system);
        assert_eq!(seen[1].tools, seen[0].tools);
        let instruction = seen[1].messages[0].visible_text();
        assert!(instruction.contains("\"reviewer\"") && instruction.contains("path:line") && instruction.contains("reread lib.rs"), "{instruction}");
    }

    struct RecordingParking {
        seen: Arc<Mutex<Vec<Completion>>>,
        log: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl Parking for RecordingParking {
        async fn park(&self, key: &str) -> bool {
            self.log.lock().unwrap().push(format!("park {key} after {}", self.seen.lock().unwrap().len()));
            true
        }
        async fn unpark(&self, key: &str) -> bool {
            self.log.lock().unwrap().push(format!("unpark {key} after {}", self.seen.lock().unwrap().len()));
            true
        }
        fn forget(&self, key: &str) {
            self.log.lock().unwrap().push(format!("forget {key}"));
        }
    }

    #[tokio::test]
    async fn a_subagent_on_the_single_slot_parks_the_conversation_around_it() {
        let (mut h, _keep) = harness(BudgetMode::Offline);
        let (local, seen) = ScriptedProvider::new(
            "local",
            vec![
                tool_call_reply("c1", "task", json!({"task": "look around", "agent": "explorer"})),
                text_reply("nothing special"),
                text_reply("done"),
            ],
        );
        h.agent.attach("qwen-local", local);
        let log = Arc::new(Mutex::new(Vec::new()));
        h.agent.set_parking("http://x", Arc::new(RecordingParking { seen: Arc::clone(&seen), log: Arc::clone(&log) }));
        h.agent.session_key = Some("s1".into());
        // Large enough to be worth a file.
        h.agent.session.push(Message::user("x".repeat(20_000)));
        h.agent.session.push(Message::assistant("noted"));
        h.agent.turn("explore", &mut |_| {}).await.unwrap();

        let log = log.lock().unwrap().clone();
        assert_eq!(log, ["park s1 after 1", "unpark s1 after 2"], "saved before the subagent's request, back before the next one");
        assert_eq!(seen.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn a_title_gives_the_slot_back_before_the_next_message() {
        let (mut h, _keep) = harness(BudgetMode::Offline);
        let (local, seen) = ScriptedProvider::new("local", vec![text_reply("read"), text_reply("Reading notes"), text_reply("ok")]);
        h.agent.attach("qwen-local", local);
        let log = Arc::new(Mutex::new(Vec::new()));
        h.agent.set_parking("http://x", Arc::new(RecordingParking { seen: Arc::clone(&seen), log: Arc::clone(&log) }));
        h.agent.session_key = Some("s1".into());
        h.agent.turn(&"x".repeat(20_000), &mut |_| {}).await.unwrap();

        // The message comes before the title has even started: it waits for it.
        let title = h.agent.title_job().unwrap();
        assert!(h.agent.title_job().is_none(), "one at a time");
        let title = tokio::spawn(title);
        h.agent.turn("next", &mut |_| {}).await.unwrap();
        assert_eq!(title.await.unwrap().as_deref(), Some("Reading notes"));
        assert_eq!(*log.lock().unwrap(), ["park s1 after 1", "unpark s1 after 2"]);
        assert!(seen.lock().unwrap()[2].messages.last().unwrap().visible_text().contains("next"));
    }

    /// On a server of two slots: one subagent takes the free slot and leaves the conversation's,
    /// two take both.
    async fn parking_log_on_two_slots(tasks: usize) -> Vec<String> {
        let (mut h, _keep) = harness(BudgetMode::Offline);
        let calls = (0..tasks)
            .map(|i| ContentBlock::ToolUse {
                id: format!("c{i}"),
                name: "task".into(),
                input: json!({"task": format!("look around {i}"), "agent": "explorer"}),
            })
            .collect::<Vec<_>>();
        let mut replies = vec![tool_call_reply("c0", "task", json!({}))];
        replies[0].message.content = calls;
        replies.extend((0..tasks).map(|_| text_reply("nothing special")));
        replies.push(text_reply("done"));
        let (local, seen) = ScriptedProvider::new("local", replies);
        h.agent.attach("qwen-local", local);
        h.agent.set_server_slots("http://x", 2);
        let log = Arc::new(Mutex::new(Vec::new()));
        h.agent.set_parking("http://x", Arc::new(RecordingParking { seen, log: Arc::clone(&log) }));
        h.agent.session_key = Some("s1".into());
        h.agent.session.push(Message::user("x".repeat(20_000)));
        h.agent.session.push(Message::assistant("noted"));
        h.agent.turn("explore", &mut |_| {}).await.unwrap();
        log.lock().unwrap().clone()
    }

    #[tokio::test]
    async fn subagents_that_take_every_slot_park_the_conversation() {
        let log = parking_log_on_two_slots(2).await;
        assert_eq!(log.len(), 2, "{log:?}");
        assert!(log[0].starts_with("park s1") && log[1].starts_with("unpark s1"), "{log:?}");
        assert!(parking_log_on_two_slots(1).await.is_empty(), "one subagent leaves the conversation's slot alone");
    }

    #[test]
    fn the_slot_ledger_counts_every_holder_and_gives_back_on_drop() {
        let ledger = Arc::new(SlotLedger::default());
        let a = ledger.take("srv");
        let b = ledger.take("srv");
        assert_eq!(ledger.used("srv"), 2);
        assert_eq!(ledger.used("other"), 0);
        drop(a);
        assert_eq!(ledger.used("srv"), 1);
        drop(b);
        assert_eq!(ledger.used("srv"), 0);
    }

    #[tokio::test]
    async fn a_pause_stops_the_subagent_at_its_safe_point_and_resumes_it_where_it_was() {
        let (mut h, _keep) = harness(BudgetMode::Offline);
        let (local, seen) = ScriptedProvider::new(
            "local",
            vec![
                tool_call_reply("c1", "task", json!({"task": "find the config", "agent": "explorer"})),
                tool_call_reply("s1", "list", json!({"path": "."})),
                text_reply("the config is in po.toml"),
                text_reply("done"),
            ],
        );
        h.agent.attach("qwen-local", local);
        let pause = h.agent.pause_handle();
        h.agent
            .turn("where is the config?", &mut |e| {
                // The user pauses while the subagent works.
                if matches!(e, AgentEvent::Delegated { .. }) {
                    pause.store(true, Ordering::Relaxed);
                }
            })
            .await
            .unwrap();
        assert!(h.agent.is_paused());
        assert_eq!(seen.lock().unwrap().len(), 2, "the subagent stopped after its first tool");
        let saved = h.agent.paused_turn().unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].messages.len(), 3, "its task, its call, the result: nothing lost");
        // It survives a save and a load, as after a restart.
        let text = serde_json::to_string(&saved).unwrap();
        let reloaded: Vec<PausedSubagent> = serde_json::from_str(&text).unwrap();
        h.agent.restore_paused(reloaded);

        h.agent.resume(&mut |_| {}).await.unwrap();
        assert!(!h.agent.is_paused());
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 4);
        assert_eq!(seen[2].messages.len(), 3, "the subagent goes on from its own conversation");
        let results = seen[3].messages.last().unwrap().content[0].as_text().to_owned();
        assert!(results.contains("po.toml"), "the real result replaced the placeholder: {results}");
    }

    #[tokio::test]
    async fn a_short_conversation_is_not_parked() {
        let (mut h, _keep) = harness(BudgetMode::Offline);
        let (local, seen) = ScriptedProvider::new(
            "local",
            vec![
                tool_call_reply("c1", "task", json!({"task": "look around", "agent": "explorer"})),
                text_reply("nothing special"),
                text_reply("done"),
            ],
        );
        h.agent.attach("qwen-local", local);
        let log = Arc::new(Mutex::new(Vec::new()));
        h.agent.set_parking("http://x", Arc::new(RecordingParking { seen, log: Arc::clone(&log) }));
        h.agent.session_key = Some("s1".into());
        h.agent.turn("explore", &mut |_| {}).await.unwrap();
        assert!(log.lock().unwrap().is_empty(), "read again in a few seconds: no file");
    }

    #[tokio::test]
    async fn a_read_only_subagent_cannot_write() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let (cloud, _) = ScriptedProvider::new(
            "cloud",
            vec![
                tool_call_reply("c1", "task", json!({"task": "reread", "agent": "reviewer"})),
                tool_call_reply("s1", "write", json!({"path": "x.txt", "content": "hijack"})),
                text_reply("I changed nothing"),
                text_reply("finished"),
            ],
        );
        h.agent.attach("opus", cloud);
        h.agent.turn("reread", &mut |e| h.events.push(e)).await.unwrap();
        assert!(!h._dir.path().join("x.txt").exists(), "the write is refused at execution");
    }

    #[tokio::test]
    async fn a_role_can_be_given_to_another_model() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.subagent_settings.models.insert("builder".into(), "qwen-local".into());
        let (cloud, _) = ScriptedProvider::new(
            "cloud",
            vec![tool_call_reply("c1", "task", json!({"task": "add a test", "agent": "builder"})), text_reply("done")],
        );
        let (local, seen_local) = ScriptedProvider::new("local", vec![text_reply("test added")]);
        h.agent.attach("opus", cloud);
        h.agent.attach("qwen-local", local);
        h.agent.turn("test", &mut |e| h.events.push(e)).await.unwrap();
        let seen = seen_local.lock().unwrap();
        assert_eq!(seen.len(), 1, "the per-role setting overrides the router");
        assert!(seen[0].tools.iter().any(|t| t.name == "bash"), "a builder has the full tools");
    }

    #[tokio::test]
    async fn an_unknown_subagent_is_explained_to_the_model() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let (cloud, _) = ScriptedProvider::new(
            "cloud",
            vec![tool_call_reply("c1", "task", json!({"task": "x", "agent": "ghost"})), text_reply("never mind")],
        );
        h.agent.attach("opus", cloud);
        h.agent.turn("x", &mut |e| h.events.push(e)).await.unwrap();
        let explained = h.agent.session.messages.iter().flat_map(|m| &m.content).any(|b| {
            matches!(b, ContentBlock::ToolResult { content, is_error: true, .. } if content.contains("available: explorer"))
        });
        assert!(explained);
    }

    /// Provider whose subagents only answer if two of them wait at the same time: proves that
    /// tasks really run in parallel.
    struct Rendezvous {
        barrier: tokio::sync::Barrier,
        main: Mutex<Vec<CompletionResponse>>,
    }

    #[async_trait]
    impl Provider for Rendezvous {
        fn name(&self) -> &str {
            "rdv"
        }

        async fn complete(&self, request: &Completion) -> Result<CompletionResponse, ProviderError> {
            if request.messages.first().is_some_and(|m| m.visible_text().starts_with("[Subagent")) {
                return match tokio::time::timeout(std::time::Duration::from_millis(400), self.barrier.wait()).await {
                    Ok(_) => Ok(text_reply("found")),
                    Err(_) => Err(ProviderError::Transport("alone at the rendezvous".into())),
                };
            }
            if request.require_tool {
                return Ok(auto_done());
            }
            Ok(self.main.lock().unwrap().remove(0))
        }
    }

    fn two_tasks() -> CompletionResponse {
        let mut r = tool_call_reply("c1", "task", json!({"task": "search a", "agent": "explorer"}));
        r.message.content.push(ContentBlock::ToolUse {
            id: "c2".into(),
            name: "task".into(),
            input: json!({"task": "search b", "agent": "explorer"}),
        });
        r
    }

    async fn run_two_subagents_with(slots: usize) -> usize {
        let (mut h, _keep) = two_servers(BudgetMode::Offline);
        h.agent.subagent_settings.models.clear();
        h.agent.set_server_slots("http://127.0.0.1:8080/v1", slots);
        let provider = Arc::new(Rendezvous {
            barrier: tokio::sync::Barrier::new(2),
            main: Mutex::new(vec![two_tasks(), text_reply("finished")]),
        });
        h.agent.attach("strata", provider);
        h.agent.turn("search", &mut |e| h.events.push(e)).await.unwrap();
        h.agent
            .session
            .messages
            .iter()
            .flat_map(|m| &m.content)
            .filter(|b| matches!(b, ContentBlock::ToolResult { is_error: false, .. }))
            .count()
    }

    #[tokio::test]
    async fn two_slots_run_two_subagents_together() {
        assert_eq!(run_two_subagents_with(2).await, 2);
    }

    #[tokio::test]
    async fn a_single_slot_runs_them_one_after_the_other() {
        assert!(run_two_subagents_with(1).await < 2, "in series, the first waits alone and gives up");
    }

    #[tokio::test]
    async fn the_parallelism_setting_overrides_the_server() {
        let (mut h, _keep) = two_servers(BudgetMode::Offline);
        h.agent.subagent_settings.models.clear();
        h.agent.set_server_slots("http://127.0.0.1:8080/v1", 4);
        h.agent.subagent_settings.max_parallel = Some(1);
        let (provider, _) = ScriptedProvider::new("strata", vec![text_reply("ok")]);
        h.agent.attach("strata", provider);
        h.agent.turn("x", &mut |e| h.events.push(e)).await.unwrap();
        let strata = h.agent.router().get("strata").cloned().unwrap();
        assert_eq!(h.agent.parallel_limit(&strata), 1);
        assert!(!h.agent.can_run_in_background(&strata), "one slot: the main agent must wait");
    }

    #[test]
    fn a_data_result_keeps_the_calls_own_line() {
        let data = ToolOutcome::ok("c", "{\n  \"drafts\": []\n}");
        assert_eq!(finished_line(&data, "{\"action\":\"workflows\"}"), "{\"action\":\"workflows\"}");
        assert_eq!(finished_line(&ToolOutcome::ok("c", "3 files\nmore"), "x"), "3 files");
        assert_eq!(finished_line(&ToolOutcome::error("c", "{"), "x"), "{", "an error says itself");
        assert_eq!(summarize_call("studio", &json!({"action": "node_info", "name": "QwenImage"})), "node_info · QwenImage");
        assert_eq!(summarize_call("studio", &json!({"spec": {"a": 1}})), "{\"spec\":{\"a\":1}}");
    }

    #[tokio::test]
    async fn the_parallelism_setting_never_exceeds_the_server() {
        let (mut h, _keep) = two_servers(BudgetMode::Offline);
        h.agent.subagent_settings.models.clear();
        h.agent.set_server_slots("http://127.0.0.1:8080/v1", 1);
        h.agent.subagent_settings.max_parallel = Some(2);
        let (provider, seen) = ScriptedProvider::new("strata", vec![text_reply("ok")]);
        h.agent.attach("strata", provider);
        h.agent.turn("x", &mut |e| h.events.push(e)).await.unwrap();
        let strata = h.agent.router().get("strata").cloned().unwrap();
        assert_eq!(h.agent.parallel_limit(&strata), 1, "a single-slot server only queues a second request");
        assert!(!h.agent.can_run_in_background(&strata));
        let seen = seen.lock().unwrap();
        assert!(seen[0].tools.iter().any(|t| t.name == "task" && t.input_schema["properties"]["background"].is_null()));
    }

    #[tokio::test]
    async fn a_subagent_taken_up_again_goes_on_in_its_card() {
        let (mut h, _keep) = two_servers(BudgetMode::Offline);
        h.agent.subagent_settings.models.clear();
        let progress = tempfile::tempdir().unwrap();
        h.agent.set_progress_dir(progress.path().to_path_buf());
        let (provider, _) = ScriptedProvider::new("strata", vec![text_reply("ok")]);
        h.agent.attach("strata", provider);
        h.agent.turn("x", &mut |e| h.events.push(e)).await.unwrap();
        let first = match h.agent.prepare_subagent("c1", &json!({"task": "search", "agent": "explorer"}), &mut |_| {}) {
            Ok((job, _)) => job,
            Err(outcome) => panic!("{}", outcome.content),
        };
        assert_eq!(first.card, "c1");
        first.progress.keep_failed("c1", &[Message::user("search")]);
        let again = h.agent.prepare_subagent("c2", &json!({"task": "finish", "agent": "explorer", "resume": "c1"}), &mut |_| {}).ok().unwrap().0;
        again.progress.keep_failed("c2", &[Message::user("search")]);
        let third = h.agent.prepare_subagent("c3", &json!({"task": "finish", "agent": "explorer", "resume": "c2"}), &mut |_| {}).ok().unwrap().0;
        assert_eq!((again.card.as_str(), third.card.as_str()), ("c1", "c1"), "every run taken up again shows in the first one's card");
        let mut events = Vec::new();
        delegated(&mut |e| events.push(e), &third, "finish".into(), true);
        assert!(matches!(events.as_slice(), [AgentEvent::Notice(_)]), "not a new subagent in the conversation");
    }

    #[tokio::test]
    async fn sessions_sharing_a_server_see_each_others_slots_at_once() {
        let (mut h, _keep) = two_servers(BudgetMode::Offline);
        h.agent.subagent_settings.models.clear();
        h.agent.set_server_slots("http://127.0.0.1:8080/v1", 3);
        let (provider, _) = ScriptedProvider::new("strata", vec![text_reply("ok")]);
        h.agent.attach("strata", provider);
        h.agent.turn("x", &mut |e| h.events.push(e)).await.unwrap();
        let strata = h.agent.router().get("strata").cloned().unwrap();
        let endpoint = endpoint_key(&strata);
        let ledger = Arc::new(SlotLedger::default());
        h.agent.share_slots(ledger.clone());
        assert_eq!(h.agent.session_slots(), 3);
        // Po Labs works on one slot, this session's turn holds another: one is left.
        let _labs = ledger.take(&endpoint);
        h.agent.hold_turn_slot();
        assert!(h.agent.can_run_in_background(&strata), "one slot left: the first to ask gets it");
        // Po Labs asked first: nothing is left for this session.
        let labs_subagent = ledger.take(&endpoint);
        assert!(!h.agent.can_run_in_background(&strata), "taken by Po Labs, seen at once");
        drop(labs_subagent);
        assert!(h.agent.can_run_in_background(&strata), "given back as soon as it is done");
        h.agent.end_turn_slot();
        assert_eq!(ledger.used(&endpoint), 1);
    }

    #[tokio::test]
    async fn a_background_task_lets_the_agent_continue_then_returns_its_result() {
        let (mut h, _keep) = two_servers(BudgetMode::Offline);
        h.agent.subagent_settings.models.clear();
        h.agent.set_server_slots("http://127.0.0.1:8080/v1", 2);
        let (provider, seen) = ScriptedProvider::new(
            "strata",
            vec![
                tool_call_reply("c1", "task", json!({"task": "search", "agent": "explorer", "background": true})),
                text_reply("I carry on my own"),
                text_reply("background result"),
                text_reply("final synthesis"),
            ],
        );
        h.agent.attach("strata", provider);
        h.agent.turn("x", &mut |e| h.events.push(e)).await.unwrap();
        assert!(h.events.iter().any(|e| matches!(e, AgentEvent::Delegated { background: true, .. })));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 4);
        assert!(seen[0].tools.iter().any(|t| t.name == "task" && t.input_schema["properties"]["background"].is_object()));
        let handed_over = seen[3].messages.last().unwrap().visible_text();
        assert!(handed_over.contains("background result") && handed_over.contains("explorer"), "{handed_over}");
        assert_eq!(h.agent.background_count(), 0);
    }

    struct Answers(question::Answer);

    #[async_trait]
    impl question::Asker for Answers {
        async fn ask(&self, _question: &question::Question) -> Option<question::Answer> {
            Some(self.0.clone())
        }
    }

    fn question_call() -> CompletionResponse {
        tool_call_reply("q1", "question", json!({"question": "Which format?", "options": [
            {"label": "JSON", "description": "readable"},
            {"label": "TOML", "description": "like Cargo"}
        ]}))
    }

    #[tokio::test]
    async fn the_users_answer_goes_back_to_the_model() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.set_asker(Arc::new(Answers(question::Answer::Choice(1))));
        let (cloud, seen) = ScriptedProvider::new("cloud", vec![question_call(), text_reply("TOML it is")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("configure", &mut |e| h.events.push(e)).await.unwrap();
        let seen = seen.lock().unwrap();
        assert!(seen[0].tools.iter().any(|t| t.name == "question"), "the tool is offered");
        let tool_result = seen[1].messages.last().unwrap();
        assert!(matches!(&tool_result.content[0], ContentBlock::ToolResult { content, is_error: false, .. } if content.contains("\"TOML\"")));
        assert!(h.events.iter().any(|e| matches!(e, AgentEvent::Asked { answer, .. } if answer == "TOML")));
    }

    #[tokio::test]
    async fn a_launched_plan_is_implemented_from_a_fresh_context() {
        let plans = tempfile::tempdir().unwrap();
        // SAFETY: only this test reads PO_PLANS_DIR.
        unsafe { std::env::set_var("PO_PLANS_DIR", plans.path()) };
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.work_mode().set(WorkMode::Plan);
        h.agent.set_asker(Arc::new(Answers(question::Answer::Choice(0))));
        let body = "## Goal\nExport the sessions.\n## Steps\n1. Add `export` to session.rs\n## Criteria\n- `cargo test` passes";
        let (cloud, seen) = ScriptedProvider::new(
            "cloud",
            vec![
                tool_call_reply("r1", "read", json!({"path": "missing.rs"})),
                tool_call_reply("p1", "plan", json!({"title": "Export", "plan": body})),
                text_reply("done"),
            ],
        );
        h.agent.attach("opus", cloud);
        h.agent.turn("ajoute l'export des sessions", &mut |e| h.events.push(e)).await.unwrap();

        assert_eq!(h.agent.work_mode().get(), WorkMode::Build, "launched in builder");
        let seen = seen.lock().unwrap();
        let fresh = &seen[2].messages;
        assert_eq!(fresh.len(), 1, "the exploration is not sent again: {fresh:?}");
        let first = fresh[0].visible_text();
        assert!(first.starts_with(plan::START_MARKER) && first.contains("> ajoute l'export des sessions") && first.contains("1. Add `export`"), "{first}");
        assert!(seen[2].tools.iter().any(|t| t.name == "recall"), "the exploration stays searchable");
        assert!(!h.agent.session.recall("missing.rs", 3).is_empty(), "the read call went to the archive");
        assert!(plans.path().join("agent-test").exists() || std::fs::read_dir(plans.path()).unwrap().count() == 1, "the plan file is written");
        assert!(session::typed_text(&first).is_empty(), "not shown as a message the user typed");
    }

    #[tokio::test]
    async fn a_sizable_change_is_reviewed_and_the_findings_go_back_to_the_model() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let root = h._dir.path().to_path_buf();
        let git = |args: &[&str]| assert!(std::process::Command::new("git").args(args).current_dir(&root).output().unwrap().status.success());
        git(&["init", "-q"]);
        std::fs::write(root.join("README.md"), "demo\n").unwrap();
        git(&["add", "-A"]);
        git(&["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-qm", "start"]);
        h.agent.set_rigor(Some(review::Rigor::Auto));
        let (cloud, seen) = ScriptedProvider::new(
            "cloud",
            vec![
                tool_call_reply("w1", "write", json!({"path": "a.py", "content": "def f():\n    return 1\n"})),
                tool_call_reply("w2", "write", json!({"path": "b.py", "content": "from a import f\nprint(f())\n"})),
                text_reply("done"),
                // The reviewer, in its own context.
                text_reply("BLOCKING a.py:2 - f returns 1, the request wants 2 - `python b.py` prints 1"),
                text_reply("f now returns 2."),
            ],
        );
        h.agent.attach("opus", cloud);
        h.agent.turn("ajoute f qui renvoie 2, et b.py qui l'affiche", &mut |e| h.events.push(e)).await.unwrap();

        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 5, "the reviewer ran once, then the model resumed once");
        let review = seen[3].messages.iter().map(|m| m.visible_text()).collect::<Vec<_>>().join("\n");
        assert!(review.contains("+++ b/a.py (new file)") && review.contains("ajoute f qui renvoie 2"), "the reviewer sees the diff and the request: {review}");
        assert!(!review.contains("README"), "nothing from before the turn");
        let back = seen[4].messages.last().unwrap().visible_text();
        assert!(back.contains("independent reviewer") && back.contains("a.py:2"), "{back}");
        assert!(h.events.iter().any(|e| matches!(e, AgentEvent::Notice(t) if t.contains("2 "))), "the user is told a review runs");
    }

    #[tokio::test]
    async fn a_small_fix_is_not_reviewed() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let root = h._dir.path().to_path_buf();
        let git = |args: &[&str]| assert!(std::process::Command::new("git").args(args).current_dir(&root).output().unwrap().status.success());
        git(&["init", "-q"]);
        std::fs::write(root.join("a.py"), "x = 1\n").unwrap();
        git(&["add", "-A"]);
        git(&["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-qm", "start"]);
        h.agent.set_rigor(Some(review::Rigor::Auto));
        let (cloud, seen) = ScriptedProvider::new(
            "cloud",
            vec![tool_call_reply("w1", "write", json!({"path": "a.py", "content": "x = 2\n"})), text_reply("done")],
        );
        h.agent.attach("opus", cloud);
        h.agent.turn("mets x à 2", &mut |e| h.events.push(e)).await.unwrap();
        assert_eq!(seen.lock().unwrap().len(), 2, "one file, two lines: no reviewer");
    }

    #[tokio::test]
    async fn a_profile_adds_to_the_base_prompt_and_can_be_swapped_or_removed() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let base = h.agent.session.system.clone();
        h.agent.set_role(Some(("retro", "Inspect binaries first.")));
        // What is added later to the prompt (the Po Labs guide) stays when the profile changes.
        h.agent.session.system.push_str("\n\n# Guide\nkept");
        h.agent.set_role(Some(("teacher", "Explain each step.")));
        let system = h.agent.session.system.clone();
        assert!(system.starts_with(&base), "the base prompt stays first");
        assert!(system.contains("# Profile: teacher") && system.contains("Explain each step."));
        assert!(!system.contains("Inspect binaries"), "the previous profile is gone");
        assert!(system.contains("# Guide\nkept"));
        assert_eq!(h.agent.role(), Some("teacher"));
        let (cloud, seen) = ScriptedProvider::new("cloud", vec![text_reply("ok")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("x", &mut |e| h.events.push(e)).await.unwrap();
        assert!(seen.lock().unwrap()[0].system.contains("Explain each step."), "the model reads it");
        h.agent.set_role(None);
        assert_eq!(h.agent.session.system, format!("{base}\n\n# Guide\nkept"));
        assert_eq!(h.agent.role(), None);
    }

    #[tokio::test]
    async fn without_an_interface_the_question_tool_is_not_offered() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let (cloud, seen) = ScriptedProvider::new("cloud", vec![text_reply("ok")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("x", &mut |e| h.events.push(e)).await.unwrap();
        assert!(!seen.lock().unwrap()[0].tools.iter().any(|t| t.name == "question"));
    }

    #[tokio::test]
    async fn a_subagent_does_not_ask_questions() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.set_asker(Arc::new(Answers(question::Answer::Choice(0))));
        let (cloud, seen) = ScriptedProvider::new(
            "cloud",
            vec![tool_call_reply("c1", "task", json!({"task": "choose", "agent": "planner"})), question_call(), text_reply("plan"), text_reply("finished")],
        );
        h.agent.attach("opus", cloud);
        h.agent.turn("x", &mut |e| h.events.push(e)).await.unwrap();
        assert!(!h.events.iter().any(|e| matches!(e, AgentEvent::Asked { .. })), "the question does not reach the user");
        let seen = seen.lock().unwrap();
        let refusal = &seen[2].messages.last().unwrap().content[0];
        assert!(matches!(refusal, ContentBlock::ToolResult { content, is_error: true, .. } if content.contains("main agent")));
    }

    /// A turn that keeps calling tools: the bound must offer it to go on, not cut it short.
    /// `max_steps` is lowered to 2 so the whole arc (three continuations, then the stop) runs
    /// in a few steps.
    fn bound_turn(max_steps: usize) -> (Agent, Vec<AgentEvent>, Arc<Mutex<Vec<Completion>>>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(Workspace::new(dir.path()));
        let router = Router::new(vec![test_model("opus", Tier::Frontier, false)], BudgetMode::MaxQuality);
        let mut agent = Agent::new(router, Registry::with_builtins(), ctx, "system", Arc::new(AutoApprove));
        agent.work_mode().set(WorkMode::Build);
        agent.max_steps = max_steps;
        let replies: Vec<CompletionResponse> = (0..300).map(|i| tool_call_reply(&format!("c{i}"), "no_such_tool", json!({}))).collect();
        let (provider, seen) = ScriptedProvider::new("cloud", replies);
        agent.attach("opus", provider);
        (agent, Vec::new(), seen, dir)
    }

    /// Reminders "tell the user where you are" carried by the session.
    fn update_reminders(agent: &Agent) -> usize {
        agent
            .session
            .messages
            .iter()
            .flat_map(|m| m.content.iter())
            .filter(|b| matches!(b, ContentBlock::Text { text } if text == UPDATE_REMINDER))
            .count()
    }

    #[tokio::test]
    async fn a_silent_working_model_is_reminded_to_tell_the_user() {
        // Nine steps of tools without a word: reminded after the 4th and the 8th.
        let (mut agent, mut events, _seen, _dir) = bound_turn(9);
        let _ = agent.turn("work", &mut |e| events.push(e)).await;
        assert!(update_reminders(&agent) >= 2, "reminded every {UPDATE_AFTER_STEPS} silent steps");

        let (mut agent, mut events, _seen, _dir) = bound_turn(9);
        agent.progress_updates = false;
        let _ = agent.turn("work", &mut |e| events.push(e)).await;
        assert_eq!(update_reminders(&agent), 0, "a subagent is never reminded");
    }

    /// A reply without a call does not end the turn, whatever it says: the next request requires
    /// a call, and the turn goes on with the work (2026-11-29: "Mon édition précédente a laissé
    /// un bloc inachevé ; je le corrige tout de suite." ended the turn with nothing done).
    #[tokio::test]
    async fn a_reply_without_a_call_does_not_end_the_turn() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.work_mode().set(WorkMode::Bypass);
        let (cloud, seen) = ScriptedProvider::new(
            "cloud",
            vec![
                text_reply("Mon édition précédente a laissé un bloc inachevé ; je le corrige tout de suite."),
                tool_call_reply("c1", "write", json!({"path": "a.txt", "content": "fixed"})),
                text_reply("Le bloc est corrigé."),
            ],
        );
        h.agent.attach("opus", cloud);
        h.agent.turn("fix it", &mut |e| h.events.push(e)).await.unwrap();
        assert_eq!(std::fs::read_to_string(h._dir.path().join("a.txt")).unwrap(), "fixed", "the announced work was done");
        let seen = seen.lock().unwrap();
        assert!(!seen[0].require_tool, "the model decides at first");
        assert!(seen[1].require_tool, "after a reply without a call, a call is required");
        assert!(seen[1].tools.iter().any(|t| t.name == DONE));
        assert!(!seen[2].require_tool, "a call went through: the model decides again");
        // The turn ended on the last words, without the `done` nor the note left in the history.
        let last = h.agent.session.messages.last().unwrap();
        assert_eq!(last.visible_text(), "Le bloc est corrigé.");
        assert!(!h.agent.session.messages.last().is_some_and(|m| m.visible_text().starts_with("[Harness")));
        let note = seen[1].messages.last().unwrap().visible_text();
        assert!(note.contains("exact names: ") && note.contains("bash") && note.contains(DONE), "{note}");
        let stopped = po_i18n::t!("agent.notice.stopped_without_answer").to_owned();
        assert!(!h.events.iter().any(|e| matches!(e, AgentEvent::Notice(n) if *n == stopped)));
    }

    /// The reply to the note without a call only says again what was said (a local model wrote
    /// its whole report twice in a row, 2026-12-10): never shown, and the turn ends on the first.
    #[tokio::test]
    async fn a_reply_to_the_note_without_a_call_is_not_shown_twice() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.work_mode().set(WorkMode::Bypass);
        let replies = vec![text_reply("Rapport complet."), text_reply("Rapport complet, redit."), text_reply("never asked")];
        let deaf = Arc::new(Deaf(Mutex::new(replies)));
        h.agent.attach("opus", deaf.clone());
        h.agent.turn("go", &mut |e| h.events.push(e)).await.unwrap();
        assert_eq!(deaf.0.lock().unwrap().len(), 1, "the note was sent once, and the turn ended");
        let shown: Vec<&String> = h.events.iter().filter_map(|e| if let AgentEvent::Text(t) | AgentEvent::TextDelta(t) = e { Some(t) } else { None }).collect();
        assert!(!shown.iter().any(|t| t.contains("redit")), "{shown:?}");
        assert!(shown.iter().any(|t| t.contains("Rapport complet.")));
        assert_eq!(h.agent.session.messages.last().unwrap().visible_text(), "Rapport complet.", "neither the note nor the repeat stays");
    }

    #[test]
    fn a_command_that_rewrites_a_file_in_place_is_told_apart() {
        for blind in [
            "sed -i 's/a/b/' src/main.rs",
            "cd app && sed -i.bak -e 's/x/y/' f.txt",
            "sed -E -i 's/a/b/g' f",
            "sed --in-place 's/a/b/' f",
            "/usr/bin/sed -ni 's/a/b/p' f",
            "perl -pi -e 's/a/b/' f.rs",
            "LANG=C sed -e 's/a/b/' -i f",
        ] {
            assert!(rewrites_in_place(blind), "{blind}");
        }
        for fine in ["sed -n '10,20p' src/main.rs", "grep -n sed -i notes.txt", "sed 's/a/b/' f > g", "echo sed-i", "cargo build"] {
            assert!(!rewrites_in_place(fine), "{fine}");
        }
    }

    /// Reads of one reply run together: two commands of one second each... are not reads; two
    /// `web_fetch` would need the network. Two `read` and a `grep` are timed by their results.
    #[tokio::test]
    async fn reads_of_one_reply_run_together_and_keep_their_order() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        std::fs::write(h._dir.path().join("a.txt"), "alpha").unwrap();
        std::fs::write(h._dir.path().join("b.txt"), "beta").unwrap();
        let mut reply = tool_call_reply("r1", "read", json!({"path": "a.txt"}));
        for (id, name, input) in [("r2", "read", json!({"path": "b.txt"})), ("g1", "grep", json!({"pattern": "beta"}))] {
            reply.message.content.push(ContentBlock::ToolUse { id: id.into(), name: name.into(), input });
        }
        let (cloud, seen) = ScriptedProvider::new("cloud", vec![reply, text_reply("lu")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("x", &mut |e| h.events.push(e)).await.unwrap();
        let seen = seen.lock().unwrap();
        let results: Vec<(String, String)> = seen[1]
            .messages
            .last()
            .unwrap()
            .content
            .iter()
            .filter_map(|b| match b {
                ContentBlock::ToolResult { tool_use_id, content, .. } => Some((tool_use_id.clone(), content.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(results.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["r1", "r2", "g1"]);
        assert!(results[0].1.contains("alpha") && results[1].1.contains("beta") && results[2].1.contains("b.txt"), "{results:?}");
    }

    #[tokio::test]
    async fn sed_in_place_is_refused_with_the_way_to_edit() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        std::fs::write(h._dir.path().join("f.txt"), "a").unwrap();
        let (cloud, seen) = ScriptedProvider::new(
            "cloud",
            vec![tool_call_reply("s", "bash", json!({"command": "sed -i 's/a/b/' f.txt"})), text_reply("ok")],
        );
        h.agent.attach("opus", cloud);
        h.agent.turn("x", &mut |e| h.events.push(e)).await.unwrap();
        assert_eq!(std::fs::read_to_string(h._dir.path().join("f.txt")).unwrap(), "a", "nothing ran");
        let seen = seen.lock().unwrap();
        assert!(matches!(&seen[1].messages.last().unwrap().content[0], ContentBlock::ToolResult { content, is_error: true, .. } if content == IN_PLACE_REFUSED));
    }

    #[test]
    fn the_markup_of_a_call_written_as_text_does_not_scroll_by() {
        let mut filter = CallMarkupFilter::default();
        let mut shown = String::new();
        for piece in ["Je lis le fichier.", "\n<tool", "_call>\n<function=Read>\n<parameter=file_path>\nsrc/a.rs\n</param", "eter>\n</function>\n</tool_call>", " Fini."] {
            shown.push_str(&filter.push(piece));
        }
        assert_eq!(shown, "Je lis le fichier. Fini.");
        // Plain text, with a lone `<`, goes through whole.
        let mut filter = CallMarkupFilter::default();
        assert_eq!(filter.push("a < b"), "a < b");
        assert_eq!(filter.push(" et <b>gras</b>"), " et <b>gras</b>");
    }

    #[test]
    fn an_unread_call_left_as_text_is_not_words_for_the_user() {
        assert!(is_call_debris("<tool_call>  </tool_call>"));
        assert!(is_call_debris("<tool_call>\n</tool_call>\n"));
        assert!(!is_call_debris("Je lance le build."));
        assert!(!is_call_debris("<tool_call> exec ls </tool_call>"), "a call with something in it is left to the parsers");
    }

    #[test]
    fn the_note_after_a_failed_forced_call_says_why() {
        let tools = vec![ToolSpec::new("bash", "", json!({})), ToolSpec::new(DONE, "", json!({}))];
        assert!(!end_note(&tools, false).contains("no valid tool call"));
        let again = end_note(&tools, true);
        assert!(again.contains("no valid tool call") && again.ends_with("bash, done.]"), "{again}");
    }

    /// Plays a script, and on its second request clears the "message waiting" flag, as the
    /// interface does when it hands the message in at the safe point.
    struct HandsIn {
        replies: Mutex<Vec<CompletionResponse>>,
        seen: Arc<Mutex<Vec<Completion>>>,
        waiting: Arc<AtomicBool>,
    }

    #[async_trait]
    impl Provider for HandsIn {
        fn name(&self) -> &str {
            "hands-in"
        }
        async fn complete(&self, request: &Completion) -> Result<CompletionResponse, ProviderError> {
            if request.require_tool {
                return Ok(auto_done());
            }
            let mut seen = self.seen.lock().unwrap();
            seen.push(request.clone());
            if seen.len() == 2 {
                self.waiting.store(false, Ordering::Relaxed);
            }
            Ok(self.replies.lock().unwrap().remove(0))
        }
    }

    /// A message of the user during a long command: the command goes on in the background, the
    /// model reads the message at once, and the command's result comes after.
    #[tokio::test]
    async fn a_long_call_goes_on_in_the_background_when_the_user_writes() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.work_mode().set(WorkMode::Bypass);
        let waiting = h.agent.message_handle();
        waiting.store(true, Ordering::Relaxed);
        let seen = Arc::new(Mutex::new(Vec::new()));
        h.agent.attach(
            "opus",
            Arc::new(HandsIn {
                replies: Mutex::new(vec![
                    tool_call_reply("b1", "bash", json!({"command": "sleep 3; echo fini-en-fond"})),
                    text_reply("Je réponds à ton message pendant que la commande tourne."),
                    text_reply("La commande a fini."),
                ]),
                seen: Arc::clone(&seen),
                waiting: waiting.clone(),
            }),
        );
        let started = std::time::Instant::now();
        h.agent.turn("lance-la", &mut |e| h.events.push(e)).await.unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        let first = seen[1].messages.last().unwrap();
        assert!(
            matches!(&first.content[0], ContentBlock::ToolResult { content, .. } if content.starts_with("Still running")),
            "the model reads the message without waiting for the command: {first:?}"
        );
        let later = seen[2].messages.last().unwrap().visible_text();
        assert!(later.contains("went on in the background") && later.contains("fini-en-fond"), "{later}");
        assert!(started.elapsed() >= std::time::Duration::from_secs(3), "the command was not cut short");
        assert!(h.agent.detached.is_empty());
    }

    /// Without a message waiting, a call is waited for in place, as before.
    #[tokio::test]
    async fn without_a_message_a_call_is_waited_for() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let (cloud, seen) = ScriptedProvider::new(
            "cloud",
            vec![tool_call_reply("b1", "bash", json!({"command": "sleep 2; echo sur-place"})), text_reply("ok")],
        );
        h.agent.attach("opus", cloud);
        h.agent.turn("x", &mut |e| h.events.push(e)).await.unwrap();
        let seen = seen.lock().unwrap();
        let result = &seen[1].messages.last().unwrap().content[0];
        assert!(matches!(result, ContentBlock::ToolResult { content, .. } if content.contains("sur-place")), "{result:?}");
    }

    #[tokio::test]
    async fn done_ends_the_turn_and_its_answer_is_the_reply() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let (cloud, seen) = ScriptedProvider::new("cloud", vec![tool_call_reply("d", DONE, json!({"answer": "Tout est prêt."}))]);
        h.agent.attach("opus", cloud);
        h.agent.turn("x", &mut |e| h.events.push(e)).await.unwrap();
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert!(h.events.iter().any(|e| matches!(e, AgentEvent::Text(t) if t == "Tout est prêt.")));
        let last = h.agent.session.messages.last().unwrap();
        assert_eq!(last.role, Role::Assistant);
        assert!(!last.has_tool_use(), "no call left without a result for the next turn");
        assert_eq!(last.visible_text(), "Tout est prêt.");
    }

    /// A local engine goes on from its cache only when the conversation comes back as it was: each
    /// request of a session starts with the whole one before it, whatever the history shows.
    #[tokio::test]
    async fn the_exact_exchange_is_kept_beside_the_tidy_history() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        // (as they come: the scripted provider answers the notes by itself)
        let cloud = Deaf(Mutex::new(vec![
                // `done` with the answer in it; words then a bare `done`; words said twice.
                tool_call_reply("d1", DONE, json!({"answer": "Prêt."})),
                text_reply("Voilà."),
                tool_call_reply("d2", DONE, json!({})),
                text_reply("Fini."),
                text_reply("Fini, encore."),
            ]));
        h.agent.attach("opus", Arc::new(cloud));
        for message in ["un", "deux", "trois"] {
            h.agent.turn(message, &mut |_| {}).await.unwrap();
        }
        let exact = |message: &Message| -> Vec<Message> {
            message
                .content
                .iter()
                .find_map(|b| match b {
                    ContentBlock::Exchange { messages } => Some(messages.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| vec![message.clone()])
        };
        let shown: Vec<_> = h.agent.session.messages.iter().map(|m| m.visible_text()).collect();
        assert_eq!(shown.len(), 6, "{shown:?}");
        assert_eq!([&shown[1], &shown[3], &shown[5]], ["Prêt.", "Voilà.", "Fini."]);

        let sent: Vec<Message> = h.agent.session.messages.iter().flat_map(exact).collect();
        let calls: Vec<_> = sent.iter().flat_map(|m| m.tool_uses().map(|(id, _, _)| id.to_owned())).collect();
        assert_eq!(calls, ["d1", "d2"], "every `done` goes back as it was called");
        assert_eq!(sent.iter().filter(|m| is_end_note(m)).count(), 2, "and the notes it answered");
        assert_eq!(sent.last().unwrap().visible_text(), "Fini, encore.");
    }

    #[tokio::test]
    async fn done_with_other_calls_waits_for_their_results() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let both = CompletionResponse {
            message: Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::ToolUse { id: "w".into(), name: "write".into(), input: json!({"path": "b.txt", "content": "x"}) },
                    ContentBlock::ToolUse { id: "d".into(), name: DONE.into(), input: json!({}) },
                ],
            },
            ..tool_call_reply("_", "x", json!({}))
        };
        let (cloud, seen) = ScriptedProvider::new("cloud", vec![both, text_reply("Écrit.")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("x", &mut |e| h.events.push(e)).await.unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2, "the turn went on to show the results");
        let results = &seen[1].messages.last().unwrap().content;
        assert!(results.iter().any(|b| matches!(b, ContentBlock::ToolResult { content, .. } if content == DONE_NOT_ALONE)));
    }

    #[tokio::test]
    async fn a_silent_done_is_asked_for_the_final_words_once() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let (cloud, seen) = ScriptedProvider::new(
            "cloud",
            vec![
                tool_call_reply("w", "write", json!({"path": "c.txt", "content": "x"})),
                tool_call_reply("d1", DONE, json!({})),
                tool_call_reply("d2", DONE, json!({})),
            ],
        );
        h.agent.attach("opus", cloud);
        h.agent.turn("x", &mut |e| h.events.push(e)).await.unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert!(matches!(&seen[2].messages.last().unwrap().content[0], ContentBlock::ToolResult { content, .. } if content == DONE_NEEDS_WORDS));
        // Accepted the second time; the history stays whole (the call has its result).
        let last = h.agent.session.messages.last().unwrap();
        assert!(matches!(&last.content[0], ContentBlock::ToolResult { tool_use_id, .. } if tool_use_id == "d2"));
    }

    /// Answers every request with text, `tool_choice` or not: a server that does not enforce it.
    struct Deaf(Mutex<Vec<CompletionResponse>>);

    #[async_trait]
    impl Provider for Deaf {
        fn name(&self) -> &str {
            "deaf"
        }
        async fn complete(&self, _: &Completion) -> Result<CompletionResponse, ProviderError> {
            Ok(self.0.lock().unwrap().remove(0))
        }
    }

    /// A server that ignores `tool_choice` cannot keep a turn going: after a few replies without a
    /// call, it is handed back and the user told why.
    #[tokio::test]
    async fn a_server_that_ignores_the_required_call_cannot_hold_the_turn() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        // The forced replies come back empty (a reply with words to the note is a repeat, which
        // ends the turn on the first: see `a_reply_to_the_note_without_a_call_is_not_shown_twice`).
        let replies: Vec<CompletionResponse> = (0..MAX_BARE_REPLIES).map(|i| text_reply(if i == 0 { "r0" } else { "" })).collect();
        h.agent.attach("opus", Arc::new(Deaf(Mutex::new(replies))));
        h.agent.turn("x", &mut |e| h.events.push(e)).await.unwrap();
        let told = po_i18n::t!("agent.notice.no_done", n = MAX_BARE_REPLIES);
        assert!(h.events.iter().any(|e| matches!(e, AgentEvent::Notice(n) if *n == told)), "{:?}", h.events);
    }

    #[tokio::test]
    async fn plan_mode_keeps_the_reply_as_the_answer() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.work_mode().set(WorkMode::Plan);
        let (cloud, seen) = ScriptedProvider::new("cloud", vec![text_reply("Voici le plan.")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("x", &mut |e| h.events.push(e)).await.unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert!(!seen[0].tools.iter().any(|t| t.name == DONE));
    }

    #[test]
    fn a_multi_line_command_is_summarised_on_one_line() {
        let input = json!({"command": "cat >> stats.py << 'EOF'
def variance(v):
    pass
EOF"});
        assert_eq!(summarize_call("bash", &input), "cat >> stats.py << 'EOF' …");
        assert_eq!(summarize_call("bash", &json!({"command": "ls -la"})), "ls -la");
        assert_eq!(first_line("

  a
"), "  a");
    }

    #[test]
    fn an_update_is_due_after_a_few_steps_or_a_long_while() {
        use std::time::Duration;
        assert!(!update_due(1, Duration::from_secs(600)), "one step is not silence");
        assert!(!update_due(3, Duration::from_secs(10)));
        assert!(update_due(UPDATE_AFTER_STEPS, Duration::ZERO));
        assert!(update_due(2, Duration::from_secs(UPDATE_AFTER_SECS)));
    }

    fn notices(events: &[AgentEvent], key: &str) -> Vec<String> {
        events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Notice(text) if text.contains(key) => Some(text.clone()),
                AgentEvent::LoopWarning { message } if message.contains(key) => Some(message.clone()),
                _ => None,
            })
            .collect()
    }

    /// A turn that makes progress: `steps` calls with each a different pattern (new information
    /// every time), then an answer.
    fn progressing_turn(max_steps: usize, steps: usize) -> (Agent, Vec<AgentEvent>, Arc<Mutex<Vec<Completion>>>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(Workspace::new(dir.path()));
        let router = Router::new(vec![test_model("opus", Tier::Frontier, false)], BudgetMode::MaxQuality);
        let mut agent = Agent::new(router, Registry::with_builtins(), ctx, "system", Arc::new(AutoApprove));
        agent.work_mode().set(WorkMode::Build);
        agent.max_steps = max_steps;
        let mut replies: Vec<CompletionResponse> =
            (0..steps).map(|i| tool_call_reply(&format!("c{i}"), "glob", json!({"pattern": format!("f{i}*.rs")}))).collect();
        replies.push(text_reply("done"));
        let (provider, seen) = ScriptedProvider::new("cloud", replies);
        agent.attach("opus", provider);
        (agent, Vec::new(), seen, dir)
    }

    #[tokio::test]
    async fn a_turn_going_round_in_circles_is_stopped_and_said() {
        po_i18n::set_lang(po_i18n::Lang::En);
        // The same failing call again and again: stopped at the first checkpoint.
        let (mut agent, mut events, seen, _dir) = bound_turn(10);
        agent.turn("keep going", &mut |e| events.push(e)).await.unwrap();
        assert_eq!(notices(&events, "round in circles").len(), 1, "stopped, and said");
        assert!(notices(&events, "Po goes on").is_empty());
        assert_eq!(seen.lock().unwrap().len(), 10);
    }

    #[tokio::test]
    async fn a_long_turn_that_makes_progress_has_no_cap_and_the_model_is_told() {
        po_i18n::set_lang(po_i18n::Lang::En);
        // 70 different calls with checkpoints every 10: well past the old cap of 4 bounds.
        let (mut agent, mut events, seen, _dir) = progressing_turn(10, 70);
        agent.turn("keep going", &mut |e| events.push(e)).await.unwrap();
        assert!(notices(&events, "round in circles").is_empty(), "never stopped");
        assert_eq!(notices(&events, "Po goes on").len(), 7, "one note per checkpoint passed");
        assert_eq!(seen.lock().unwrap().len(), 71, "every call made, then the answer");

        // The instruction travels with the tool results it follows: a message of its own after
        // them is refused by some formats, and the model must read both together.
        let seen = seen.lock().unwrap();
        let carried: Vec<&po_core::Message> = seen
            .last()
            .unwrap()
            .messages
            .iter()
            .filter(|message| message.content.iter().any(|b| matches!(b, ContentBlock::Text { text } if text.contains("Po chose to go on"))))
            .collect();
        assert_eq!(carried.len(), 7, "one instruction per checkpoint passed");
        for message in carried {
            assert_eq!(message.role, po_core::Role::User);
            assert!(message.content.iter().any(|b| matches!(b, ContentBlock::ToolResult { .. })));
        }
    }

    #[test]
    fn looping_is_told_from_progress() {
        let call = |n: u64, failed: bool| CallTrace { fingerprint: n, failed };
        let progress: std::collections::VecDeque<_> = (0..40).map(|i| call(i, false)).collect();
        assert!(!is_looping(&progress));
        let circles: std::collections::VecDeque<_> = (0..40).map(|i| call(i % 3, false)).collect();
        assert!(is_looping(&circles), "the same three calls with the same results");
        let mut failing: std::collections::VecDeque<_> = (0..30).map(|i| call(i, false)).collect();
        failing.extend((100..110).map(|i| call(i, true)));
        assert!(is_looping(&failing), "the last ten failed");
        let some_failures: std::collections::VecDeque<_> = (0..40).map(|i| call(i, i % 2 == 0)).collect();
        assert!(!is_looping(&some_failures), "failures among progress are normal");
    }

    #[tokio::test]
    async fn a_pause_at_a_checkpoint_resumes_and_finishes() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let (mut agent, mut events, seen, _dir) = progressing_turn(10, 25);
        let pause = agent.pause_handle();
        let once = std::sync::atomic::AtomicBool::new(true);
        agent.turn("keep going", &mut |e| {
            if matches!(&e, AgentEvent::LoopWarning { message } if message.contains("Po goes on")) && once.swap(false, std::sync::atomic::Ordering::Relaxed) {
                pause.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            events.push(e)
        })
        .await
        .unwrap();
        assert!(agent.is_paused(), "the turn was kept, not ended");
        agent.resume(&mut |e| events.push(e)).await.unwrap();
        assert!(!agent.is_paused());
        assert!(notices(&events, "round in circles").is_empty());
        assert_eq!(seen.lock().unwrap().len(), 26, "every call made once, then the answer");
    }

    #[tokio::test]
    async fn a_turn_that_finishes_on_its_own_is_left_alone() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let (cloud, _) = ScriptedProvider::new("cloud", vec![write_call(), text_reply("done")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("write x.txt", &mut |e| h.events.push(e)).await.unwrap();
        assert!(notices(&h.events, "Po goes on").is_empty());
        assert!(notices(&h.events, "round in circles").is_empty());
        assert!(h._dir.path().join("x.txt").exists());
    }

    #[tokio::test]
    async fn without_a_free_slot_the_background_task_is_awaited() {
        let (mut h, _keep) = two_servers(BudgetMode::Offline);
        h.agent.subagent_settings.models.clear();
        let (provider, seen) = ScriptedProvider::new(
            "strata",
            vec![
                tool_call_reply("c1", "task", json!({"task": "search", "agent": "explorer", "background": true})),
                text_reply("found"),
                text_reply("finished"),
            ],
        );
        h.agent.attach("strata", provider);
        h.agent.turn("x", &mut |e| h.events.push(e)).await.unwrap();
        let seen = seen.lock().unwrap();
        assert!(seen[0].tools.iter().any(|t| t.name == "task" && t.input_schema["properties"]["background"].is_null()), "not offered with a single slot");
        assert!(h.events.iter().any(|e| matches!(e, AgentEvent::Delegated { background: false, .. })));
        assert_eq!(seen.len(), 3);
    }

    #[tokio::test]
    async fn compaction_targets_local_model_window_in_offline_mode_even_with_larger_cloud_model() {
        // The notice is read in English: said here, not left to whichever test ran before.
        po_i18n::set_lang(po_i18n::Lang::En);
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(Workspace::new(dir.path()));
        let mut local = test_model("local", Tier::Small, true);
        local.context_window = 10_000;
        let mut cloud = test_model("cloud", Tier::Frontier, false);
        cloud.context_window = 128_000;

        let router = Router::new(vec![local, cloud], BudgetMode::Offline);
        let mut agent = Agent::new(router, Registry::with_builtins(), ctx, "sys", Arc::new(AutoApprove));
        agent.work_mode().set(WorkMode::Build);
        let (provider, _) = ScriptedProvider::new(
            "local",
            vec![text_reply("summary"), text_reply("answer")],
        );
        agent.attach("local", provider);

        agent.session.push(Message::user("z".repeat(35_000)));

        let mut events = Vec::new();
        let result = agent.turn("and now?", &mut |e| events.push(e)).await;

        assert!(result.is_ok(), "the session must compact for local model and succeed");
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Notice(t) if t.contains("shortened"))), "{events:?}");
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Text(_))));
    }

    #[tokio::test]
    async fn context_overflow_from_provider_auto_compacts_and_retries() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let attempts = Arc::new(Mutex::new(0));
        h.agent.attach(
            "opus",
            Arc::new(FlakyProvider {
                remaining_failures: Mutex::new(1),
                error: || ProviderError::ContextOverflow {
                    tokens: 14000,
                    window: 12000,
                },
                attempts: Arc::clone(&attempts),
            }),
        );
        h.agent.session.push(Message::user("long prior message ".repeat(500)));

        let result = h.agent.turn("hello", &mut |e| h.events.push(e)).await;
        assert!(result.is_ok(), "must recover from context overflow by compacting");
        assert_eq!(*attempts.lock().unwrap(), 2, "one overflow failure then success after compaction");
        assert!(h.events.contains(&AgentEvent::Text("at last".into())));
    }

    /// Senses for the tests: a terminal whose phone stays for the first `stays` looks, then leaves.
    struct FakeSenses {
        looks: std::sync::atomic::AtomicUsize,
        stays: usize,
    }

    impl FakeSenses {
        fn new(stays: usize) -> Arc<Self> {
            Arc::new(Self { looks: std::sync::atomic::AtomicUsize::new(0), stays })
        }
    }

    #[async_trait]
    impl awareness::Senses for FakeSenses {
        fn interface(&self) -> awareness::Interface {
            awareness::Interface::Terminal
        }
        fn phone_connected(&self) -> bool {
            self.looks.fetch_add(1, Ordering::Relaxed) < self.stays
        }
        async fn other_models(&self, _own: &str) -> Vec<String> {
            Vec::new()
        }
    }

    /// What the model read as the user's message at each turn.
    fn typed_messages(agent: &Agent) -> Vec<String> {
        agent
            .session
            .messages
            .iter()
            .filter(|m| m.role == Role::User && m.content.iter().all(|b| matches!(b, ContentBlock::Text { .. })))
            .map(Message::visible_text)
            .collect()
    }

    #[tokio::test]
    async fn the_state_is_told_once_then_only_what_changes() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.set_senses(FakeSenses::new(2));
        let (cloud, _seen) = ScriptedProvider::new("cloud", vec![text_reply("a"), text_reply("b"), text_reply("c")]);
        h.agent.attach("opus", cloud);
        for input in ["one", "two", "three"] {
            h.agent.turn(input, &mut |e| h.events.push(e)).await.unwrap();
        }
        let said = typed_messages(&h.agent);
        assert!(said[0].contains("[Po state]") && said[0].contains("interface: terminal") && said[0].contains("phone: connected"), "{}", said[0]);
        assert!(said[0].ends_with("one"));
        assert_eq!(said[1], "two", "nothing changed: nothing said");
        // The third look at the phone says it left; only that is told.
        assert!(said[2].contains("phone: not connected") && !said[2].contains("interface:"), "{}", said[2]);
    }

    #[tokio::test]
    async fn awareness_off_or_without_senses_tells_nothing() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let (cloud, _seen) = ScriptedProvider::new("cloud", vec![text_reply("a"), text_reply("b")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("no senses", &mut |e| h.events.push(e)).await.unwrap();
        h.agent.set_senses(FakeSenses::new(9));
        h.agent.awareness = false;
        h.agent.turn("switched off", &mut |e| h.events.push(e)).await.unwrap();
        assert!(typed_messages(&h.agent).iter().all(|m| !m.contains("[Po state]")));
    }

    #[tokio::test]
    async fn a_phone_leaving_during_a_turn_is_told_with_the_next_tool_results() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        // Seen once at the turn's start, gone by the first tool result.
        h.agent.set_senses(FakeSenses::new(1));
        let (cloud, seen) =
            ScriptedProvider::new("cloud", vec![tool_call_reply("r1", "read", json!({"path": "none.txt"})), text_reply("done")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("look", &mut |e| h.events.push(e)).await.unwrap();
        {
            let seen = seen.lock().unwrap();
            let results = seen[1].messages.last().unwrap();
            let note: String = results
                .content
                .iter()
                .filter_map(|b| if let ContentBlock::Text { text } = b { Some(text.as_str()) } else { None })
                .collect();
            assert!(note.contains("[Po state]") && note.contains("phone: not connected"), "{note}");
        }
        // Told once: not again at the next turn's start.
        let (cloud, _seen) = ScriptedProvider::new("cloud", vec![text_reply("again")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("next", &mut |e| h.events.push(e)).await.unwrap();
        assert_eq!(typed_messages(&h.agent).last().unwrap(), "next");
    }

    #[tokio::test]
    async fn the_context_passing_ninety_percent_is_told_in_the_turn() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.set_senses(FakeSenses::new(usize::MAX));
        h.agent.announced_state = vec!["phone: connected".into()];
        let note = h.agent.mid_turn_note(95, 100).unwrap();
        assert!(note.contains("context: over 90% full"), "{note}");
        assert!(h.agent.mid_turn_note(96, 100).is_none(), "told once");
        assert!(h.agent.mid_turn_note(50, 100).is_none(), "below the step, nothing");
    }

    #[tokio::test]
    async fn a_tool_failing_twice_the_same_way_is_told_and_journaled() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.set_senses(FakeSenses::new(usize::MAX));
        let journal = Arc::new(Mutex::new(Vec::new()));
        let sink_journal = journal.clone();
        h.agent.set_friction_recorder(Arc::new(move |f: &awareness::Friction| sink_journal.lock().unwrap().push(f.clone())));
        let (cloud, _seen) = ScriptedProvider::new(
            "cloud",
            vec![
                tool_call_reply("r1", "read", json!({"path": "one.txt"})),
                tool_call_reply("r2", "read", json!({"path": "two.txt"})),
                text_reply("cannot"),
                text_reply("still cannot"),
            ],
        );
        h.agent.attach("opus", cloud);
        h.agent.turn("read them", &mut |e| h.events.push(e)).await.unwrap();
        h.agent.turn("again", &mut |e| h.events.push(e)).await.unwrap();
        let said = typed_messages(&h.agent);
        assert!(said[1].contains("failing[read]"), "{said:?} {:?}", h.agent.failures);
        let journal = journal.lock().unwrap();
        let errors: Vec<_> = journal.iter().filter(|f| f.kind == awareness::FrictionKind::ToolError).collect();
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[0].key, errors[1].key, "one snag, whatever the file");
        assert!(errors[0].key.starts_with("read|") && errors[0].detail.chars().count() <= 200);
    }

    #[tokio::test]
    async fn a_question_set_aside_is_reminded_then_forgotten() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.set_senses(FakeSenses::new(usize::MAX));
        h.agent.set_asker(Arc::new(Answers(question::Answer::Declined)));
        let mut script = vec![question_call(), text_reply("noted")];
        script.extend((0..8).map(|_| text_reply("ok")));
        let (cloud, _seen) = ScriptedProvider::new("cloud", script);
        h.agent.attach("opus", cloud);
        for turn in 0..9 {
            h.agent.turn(&format!("turn {turn}"), &mut |e| h.events.push(e)).await.unwrap();
        }
        let reminded: Vec<usize> = typed_messages(&h.agent)
            .iter()
            .enumerate()
            .filter(|(_, t)| t.contains("set aside: you left \"Which format?\""))
            .map(|(i, _)| i)
            .collect();
        assert_eq!(reminded, [1, 4, 7], "the next turn, then every third, three times at most");
        assert!(h.agent.deferred.is_empty());
    }

    #[tokio::test]
    async fn asking_again_drops_the_set_aside_question() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.deferred.push(awareness::Deferred::new("Old?"));
        h.agent.set_asker(Arc::new(Answers(question::Answer::Choice(0))));
        let (cloud, _seen) = ScriptedProvider::new("cloud", vec![question_call(), text_reply("ok")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("go", &mut |e| h.events.push(e)).await.unwrap();
        assert!(h.agent.deferred.is_empty());
    }

    #[tokio::test]
    async fn the_state_view_shows_what_the_model_would_read() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        assert!(h.agent.state_view().await.is_none(), "no senses: nothing to show");
        h.agent.set_senses(FakeSenses::new(usize::MAX));
        let view = h.agent.state_view().await.unwrap();
        assert!(view.announced.is_empty() && view.next.as_deref().is_some_and(|n| n.contains("interface: terminal")));
        let (cloud, _seen) = ScriptedProvider::new("cloud", vec![text_reply("a")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("hi", &mut |e| h.events.push(e)).await.unwrap();
        let view = h.agent.state_view().await.unwrap();
        assert!(view.next.is_none() && view.announced == view.current);
    }

    fn journal_of(agent: &mut Agent) -> Arc<Mutex<Vec<awareness::Friction>>> {
        let journal = Arc::new(Mutex::new(Vec::new()));
        let sink_journal = journal.clone();
        agent.set_friction_recorder(Arc::new(move |f: &awareness::Friction| sink_journal.lock().unwrap().push(f.clone())));
        journal
    }

    #[tokio::test]
    async fn a_cut_call_a_cut_reply_and_a_set_aside_question_are_journaled() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let journal = journal_of(&mut h.agent);
        h.agent.set_asker(Arc::new(Answers(question::Answer::Declined)));
        let (provider, _seen) = ScriptedProvider::new(
            "cloud",
            vec![
                cut_call_reply("w1", "write", r#"{"path": "x.txt", "content": "once upon a"#),
                question_call(),
                text_reply("done"),
            ],
        );
        h.agent.attach("opus", provider);
        h.agent.session_key = Some("sess-1".into());
        h.agent.turn("write x.txt", &mut |e| h.events.push(e)).await.unwrap();
        let kinds: Vec<_> = journal.lock().unwrap().iter().map(|f| f.kind).collect();
        assert!(kinds.contains(&awareness::FrictionKind::OutputTruncated), "{kinds:?}");
        assert!(!kinds.contains(&awareness::FrictionKind::InvalidArgs), "a cut call is the truncation, once: {kinds:?}");
        assert!(kinds.contains(&awareness::FrictionKind::QuestionSetAside), "{kinds:?}");
        let journal = journal.lock().unwrap();
        assert!(journal.iter().all(|f| f.model == "opus" && f.session.as_deref() == Some("sess-1")));
        // The cut call is the model's own doing: it is not also counted as a tool's failure.
        assert!(!kinds.contains(&awareness::FrictionKind::ToolError));
    }

    #[test]
    fn an_interrupted_turn_is_journaled() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        let journal = journal_of(&mut h.agent);
        h.agent.session.push(Message::user("hi"));
        h.agent.keep_after_interruption(0);
        assert_eq!(journal.lock().unwrap()[0].kind, awareness::FrictionKind::Interrupted);
    }

    #[tokio::test]
    async fn a_shell_exiting_non_zero_is_not_a_failure_of_the_tool() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.set_senses(FakeSenses::new(usize::MAX));
        let journal = journal_of(&mut h.agent);
        let (cloud, _seen) = ScriptedProvider::new(
            "cloud",
            vec![
                tool_call_reply("b1", "bash", json!({"command": "exit 1"})),
                tool_call_reply("b2", "bash", json!({"command": "exit 1"})),
                text_reply("nothing found"),
                text_reply("ok"),
            ],
        );
        h.agent.attach("opus", cloud);
        h.agent.turn("search", &mut |e| h.events.push(e)).await.unwrap();
        h.agent.turn("again", &mut |e| h.events.push(e)).await.unwrap();
        assert!(!typed_messages(&h.agent)[1].contains("failing[bash]"));
        assert!(journal.lock().unwrap().iter().all(|f| f.kind != awareness::FrictionKind::ToolError));
        assert!(h.agent.failures.is_empty());
        assert!(!is_ordinary_failure("bash", "exit code 2\n\nboom"));
        assert!(is_ordinary_failure("bash", "command interrupted after 120 s - rerun it"));
        assert!(is_ordinary_failure("read", "exit code 2"), "only the shell's own exit code");
    }

    #[tokio::test]
    async fn a_new_conversation_forgets_the_old_ones_questions_and_is_told_the_basics_again() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.set_senses(FakeSenses::new(usize::MAX));
        let (cloud, _seen) = ScriptedProvider::new("cloud", vec![text_reply("a"), text_reply("b")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("first", &mut |e| h.events.push(e)).await.unwrap();
        h.agent.deferred.push(awareness::Deferred::new("Old question?"));
        h.agent.reset_awareness();
        h.agent.session.messages.clear();
        h.agent.turn("fresh", &mut |e| h.events.push(e)).await.unwrap();
        let said = typed_messages(&h.agent);
        assert!(said[0].contains("interface: terminal") && !said[0].contains("Old question"), "{}", said[0]);
    }

    #[tokio::test]
    async fn the_user_is_away_from_the_end_of_the_last_turn_not_its_start() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        h.agent.set_senses(FakeSenses::new(usize::MAX));
        let (cloud, _seen) = ScriptedProvider::new("cloud", vec![text_reply("a"), text_reply("b"), text_reply("c")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("one", &mut |e| h.events.push(e)).await.unwrap();
        assert!(h.agent.last_turn_end.is_some(), "set when the turn ends");
        // The turn began 20 minutes ago but ended just now: nobody was away.
        h.agent.turn("two", &mut |e| h.events.push(e)).await.unwrap();
        assert!(!typed_messages(&h.agent)[1].contains("away:"));
        h.agent.last_turn_end = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(25 * 60));
        h.agent.turn("three", &mut |e| h.events.push(e)).await.unwrap();
        assert!(typed_messages(&h.agent)[2].contains("away: the user was gone 25 min"), "{}", typed_messages(&h.agent)[2]);
    }

    #[tokio::test]
    async fn a_mention_inside_a_reminder_attaches_nothing() {
        let (mut h, _keep) = harness(BudgetMode::MaxQuality);
        std::fs::write(h._dir.path().join("secret.txt"), "private\n").unwrap();
        h.agent.set_senses(FakeSenses::new(usize::MAX));
        h.agent.deferred.push(awareness::Deferred::new("Should I read @secret.txt?"));
        let (cloud, _seen) = ScriptedProvider::new("cloud", vec![text_reply("a")]);
        h.agent.attach("opus", cloud);
        h.agent.turn("hello", &mut |e| h.events.push(e)).await.unwrap();
        assert!(typed_messages(&h.agent)[0].contains("@secret.txt"), "the reminder is there");
        assert!(
            !h.events.iter().any(|e| matches!(e, AgentEvent::Notice(t) if t.contains("secret.txt"))),
            "but nothing was attached: {:?}",
            h.events
        );
        let attached = h.agent.session.messages[0].visible_text();
        assert!(!attached.contains("private"), "{attached}");
    }

    #[test]
    fn a_question_is_kept_short_and_on_one_line() {
        let d = awareness::Deferred::new(format!("Which\n\n  format {}?", "x".repeat(200)));
        assert!(!d.question.contains('\n') && d.question.chars().count() <= 83, "{}", d.question);
    }
}
