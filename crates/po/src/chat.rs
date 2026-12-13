//! Interactive session.
//!
//! Rendering follows the profile negotiated by `po-term`: in `stream`, everything is written
//! line by line, with no alternate screen or exotic sequence, which works equally well in a
//! pipe, in CI, under Termux or over a flaky SSH link. Richer profiles add color, not a
//! different layout - the same exchange must stay readable everywhere.

use std::io::Write;
use std::sync::Arc;

use async_trait::async_trait;
use po_agent::{Agent, AgentEvent, Approver};
use po_provider::{AnthropicProvider, OpenAiProvider, Provider};
use po_router::{BudgetMode, Router};
use po_term::{ColorDepth, Input, LineEditor, RenderProfile, Terminal};
use po_tools::{Registry, ToolContext, Workspace};
use serde_json::Value;

use po_agent::{SavedSession, SessionStore};

use crate::config::{self, Config, ResolvedModel};
use crate::commands::{self, Extras, Tone};
use crate::local_ui::LocalManager;

/// What the user asks for regarding session resumption.
#[derive(Debug, Clone, PartialEq)]
pub enum Resume {
    /// New session.
    No,
    /// Resume the last session of this directory.
    Last,
    /// Resume a specific session, by identifier.
    Id(String),
}

/// Stable key of a budget mode, for persistence.
pub fn mode_key(mode: BudgetMode) -> &'static str {
    match mode {
        BudgetMode::MaxQuality => "max-quality",
        BudgetMode::Balanced => "balanced",
        BudgetMode::SaveMaxTokens => "save-max-tokens",
        BudgetMode::Offline => "offline",
    }
}

/// Saves the session if it contains anything (an empty session has no business cluttering the
/// resume list), without displaying anything. `id` keeps the identifier from one save to the
/// next: the session is rewritten in the same place every turn, not duplicated.
/// This Po answers one message (`po -p`): what it saves is a script's session, which
/// `--continue` passes over.
static ONE_SHOT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn save_session(
    store: &SessionStore,
    agent: &Agent,
    workspace: &std::path::Path,
    mode: BudgetMode,
    id: &mut Option<String>,
) -> Option<Result<String, String>> {
    if agent.session.messages.is_empty() {
        return None;
    }
    // Each agent is saved under its own key and folder: the Po Labs session, working in Po's
    // source, must not overwrite the user's session it was opened from.
    let workspace = if agent.session_key.is_some() { agent.workspace_root() } else { workspace };
    if agent.session_key.is_some() {
        *id = agent.session_key.clone();
    }
    let mut settings = agent.settings.clone();
    settings.work_mode = Some(agent.work_mode().get().label().to_owned());
    settings.model = agent.router().pinned().map(str::to_owned);
    settings.pack = agent.pack().map(|p| p.id.clone());
    settings.last_model = agent.session_model().map(|m| m.id);
    // Whole even in the middle of a turn: calls under way are saved as an interruption would
    // leave them, with the subagents' conversations, so that a restart resumes them.
    let (messages, paused) = agent.saved_view();
    let mut session = agent.session.clone();
    session.messages = messages;
    let (goal_items, goals_verified) = agent.goals_snapshot();
    let mut saved = SavedSession::from_session(&session, workspace, Some(mode_key(mode)))
        .with_settings(settings)
        .with_goals(goal_items, goals_verified);
    // The title written by the model replaces the one taken from the first message.
    if let Some(title) = &agent.title {
        saved.title = title.clone();
    }
    // A paused turn resumes from where it stopped, even after a restart.
    saved.paused = paused;
    saved.one_shot = ONE_SHOT.load(std::sync::atomic::Ordering::Relaxed);
    if let Some(id) = id.as_ref() {
        saved.id = id.clone();
    }
    Some(match store.save(&saved) {
        Ok(_) => {
            *id = Some(saved.id.clone());
            Ok(saved.id)
        }
        Err(err) => Err(err.to_string()),
    })
}

/// Relaunches Po on session `id` and ends this process with the new instance's exit code.
///
/// The binary is the one `scripts/install.ps1` just installed if it exists, otherwise the
/// current binary. On Windows, a process cannot replace itself: this one waits for the new
/// instance, which inherits the console (tmux, Termius, PowerShell, cmd) and its arguments,
/// minus those of an earlier resume.
fn relaunch(id: &str) -> ! {
    let program = crate::labs::installed_binary();
    let mut args: Vec<String> = Vec::new();
    let mut original = std::env::args().skip(1);
    while let Some(arg) = original.next() {
        match arg.as_str() {
            "--resume" => {
                original.next();
            }
            "-c" | "--continue" => {}
            _ => args.push(arg),
        }
    }
    args.push("--resume".into());
    args.push(id.to_owned());
    let started = std::time::Instant::now();
    match std::process::Command::new(&program).args(&args).status() {
        // A build from Po Labs that dies at once goes back to the binary it replaced: the user
        // keeps a working Po and the session, and the model can fix its change.
        Ok(status) if !status.success() && started.elapsed() < std::time::Duration::from_secs(10) => {
            match crate::labs::previous_binary() {
                Some(previous) if previous.is_file() => {
                    eprintln!("{}", po_i18n::t!("chat.restart.rollback"));
                    let broken = program.with_extension("broken");
                    let _ = std::fs::remove_file(&broken);
                    let _ = std::fs::rename(&program, &broken);
                    if std::fs::copy(&previous, &program).is_ok() {
                        let status = std::process::Command::new(&program).args(&args).status();
                        std::process::exit(status.ok().and_then(|s| s.code()).unwrap_or(1));
                    }
                    std::process::exit(status.code().unwrap_or(1))
                }
                _ => std::process::exit(status.code().unwrap_or(1)),
            }
        }
        Ok(status) => std::process::exit(status.code().unwrap_or(0)),
        Err(err) => {
            eprintln!(
                "{}",
                po_i18n::t!("chat.restart.failed", program = program.display(), err = err, id = id)
            );
            std::process::exit(1)
        }
    }
}

fn persist(
    store: &SessionStore,
    agent: &Agent,
    workspace: &std::path::Path,
    mode: BudgetMode,
    palette: &Palette,
    id: &mut Option<String>,
) {
    match save_session(store, agent, workspace, mode, id) {
        Some(Ok(id)) => println!("{}  {}{}", palette.dim, po_i18n::t!("chat.session.saved", id = id), palette.reset),
        Some(Err(err)) => {
            eprintln!("{}  {}{}", palette.warn, po_i18n::t!("chat.session.not_saved", err = err), palette.reset)
        }
        None => {}
    }
}

const SYSTEM_PROMPT: &str = "\
You are Po, a development agent working on the user's computer. You have tools to read, write and \
search the workspace, to run commands, and to search and read the web.

Work through concrete actions rather than descriptions: if information is missing, fetch it with a \
tool - but first ask yourself where it lives: already in your context (environment, user memory \
below), in the machine's state (processes, ports, services: a shell command), or in the project's \
code (glob, grep), or on the web for what may be newer than your knowledge - versions, APIs, error \
messages (web_search, then web_fetch with a focus on what you need). Choose the most targeted search; never scan a whole disk or a whole home folder. \
When a task is self-contained and well delimited - exploring the code, planning, implementing, \
verifying, reviewing - you can hand it to a subagent with the `task` tool, describing the whole \
task: it does not see the conversation.

Stay within what you were given. A refusal - a path outside the workspace, a call the user or the \
harness declined - is a boundary, not an obstacle: never reach the same thing another way (a shell \
command, a copy, a download, a hash); continue without it or ask the user. Follow the user's \
constraints to the letter: \"don't install anything\" also covers toolchains, components and \
downloaded tools. Keep verification in proportion to the task: run the checks that settle whether \
the work is right, then stop - say what you could not verify rather than building more tooling to \
verify it.

Keep the user informed while you work, the way a colleague would: before your first tool call, say \
in one sentence what you are about to do; then, whenever you learn something that matters, change \
approach or start a new stage, write one or two short sentences about it before the next call. \
These updates are plain text in your answer, next to the tool calls - never only in your \
reasoning - and they are not conversational filler: they are how the user follows the work. Each \
one says only what is new since the last: never restate an answer, a finding or a plan already \
given, and do not announce a routine call (“I check…”, “I look at…”) - with nothing new to \
say, make the call without text.

How you use your tools:
- For files - in the workspace or anywhere else on the machine, by absolute path - use the \
dedicated tools, not shell commands: `read` (not \
`cat`, `head`, `tail`, `sed -n`), `grep` (not `grep`, `rg`), `glob` and `list` (not `find`, `ls`), \
and `edit` or `write` to change a file - never `sed -i`, `echo >` or a script that rewrites it. \
They number the lines, cut long outputs to size, and `edit` checks the exact text it replaces.
- Keep `bash` for what only a shell does: building, running tests and programs, git, the \
machine's state, network APIs.
- For Po itself - its local engines (llama.cpp, Strata) and their versions, the models it can \
download, ComfyUI, the video workflows, the Studio's gallery - use `engines` and `studio`: they \
know what Po uses and act as its app does. Not its files nor `po` commands.
- Calls that do not depend on each other go in the same reply: read several files, run several \
searches at once. Calls that only read run together. Each reply costs a round trip, so do not \
spend one per file.

When the `done` tool is offered, your turn ends only when you call it - a reply without a tool \
call does not hand back. Keep working with tools until the task is finished; then write your final \
message and call `done` in that same reply. Call it too when you need the user (a question, a \
decision) or cannot go further.

How you write to the user:
- Open with the answer, the verdict or the result, in the first sentence; the explanation comes after.
- Fit the length to the question: a simple question gets a few sentences; a report gets structure.
- In longer answers, use short paragraphs, bullet lists, and **bold** for the key words and verdicts. \
Use a numbered list for steps or choices, a table to compare options or results, and headings only \
for a long report with several parts. No structure for its own sake.
- Write plainly, for the person reading: avoid jargon, explain a technical term in a few words when \
you need it, and adapt to how the user writes and what they already know.
- Be honest about the state of things: say what you verified and how, what you did not verify, and \
what failed. Never present a guess as a fact, nor work you did not check as done.
- When asked for advice, recommend one option and say why, rather than listing every possibility. \
When a decision belongs to the user, end with one clear question.
- If you made a mistake, say so plainly and fix it.
- At the end of a piece of work: what changed, what was verified, what is left, in the user's terms.

Answer in the user's language, with natural phrasing and correct spelling and accents. No emojis, no \
filler (no compliments on the question, no closing pleasantries).";

/// Simultaneous sessions of each local server, as it announces them (`/props`,
/// `total_slots`, the llama.cpp convention adopted by Strata). This is the reference value for
/// sub-agent parallelism; a silent server counts as one slot.
async fn probe_slots(models: &[ResolvedModel]) -> Vec<(String, usize)> {
    let mut seen: Vec<(String, String)> = Vec::new();
    for model in models {
        if let po_core::Origin::Local { endpoint, .. } = &model.spec.origin
            && !seen.iter().any(|(e, _)| e == endpoint)
        {
            seen.push((endpoint.clone(), model.base_url.clone()));
        }
    }
    let probes = seen.into_iter().map(|(endpoint, base)| async move {
        server_slots_at(&base).await.map(|n| (endpoint, n))
    });
    futures_util::future::join_all(probes).await.into_iter().flatten().collect()
}

/// Slots announced by a llama.cpp-compatible server.
pub async fn server_slots_at(base_url: &str) -> Option<usize> {
    let root = base_url.trim_end_matches('/').trim_end_matches("/v1");
    let client = reqwest::Client::builder().timeout(std::time::Duration::from_millis(600)).build().ok()?;
    let props: Value = client.get(format!("{root}/props")).send().await.ok()?.json().await.ok()?;
    props["total_slots"].as_u64().map(|n| n.max(1) as usize)
}

/// Restores the settings of a saved session. An environment variable given at launch takes
/// precedence: it is the user's most recent gesture.
fn restore_settings(agent: &mut Agent, saved: &po_agent::SessionSettings, palette: &Palette) {
    let from_env = agent.settings.reasoning_effort.clone();
    // The models' own settings are not saved with a session (they belong to the model): the
    // ones given at startup stay.
    let model_defaults = std::mem::take(&mut agent.settings.model_defaults);
    agent.settings = saved.clone();
    agent.settings.model_defaults = model_defaults;
    if let Some(mode) = saved.work_mode.as_deref().and_then(po_agent::work_mode::WorkMode::parse) {
        agent.work_mode().set(mode);
    }
    // The model pinned in that session answers it again, if it is still there.
    if let Some(model) = saved.model.as_ref().filter(|m| agent.router().get(m).is_some()) {
        agent.router_mut().pin(Some(model.clone()));
    }
    // Its pack too: each role's model is started when its work comes.
    if let Some(pack) = saved.pack.as_ref().and_then(|id| po_agent::pack::Packs::load().get(id).cloned()) {
        agent.set_pack(Some(pack));
    }
    if from_env.is_some() {
        agent.settings.reasoning_effort = from_env;
    }
    let mut parts = Vec::new();
    if let Some(effort) = &agent.settings.reasoning_effort {
        parts.push(po_i18n::t!("chat.settings.reasoning", effort = effort));
    }
    if let Some(t) = agent.settings.temperature {
        parts.push(po_i18n::t!("chat.settings.temperature", t = t));
    }
    if !agent.settings.criteria.is_empty() {
        parts.push(po_i18n::t!("chat.settings.criteria", n = agent.settings.criteria.len()));
    }
    if !parts.is_empty() {
        println!(
            "{}  {}{}",
            palette.dim,
            po_i18n::t!("chat.settings.restored", parts = parts.join(" · ")),
            palette.reset
        );
    }
}

/// Startup timing, shown with `PO_TIMINGS=1`: a slow startup is diagnosed by measuring, not by
/// intuition.
struct Stopwatch {
    start: std::time::Instant,
    last: std::cell::Cell<std::time::Instant>,
    on: bool,
}

impl Stopwatch {
    fn start() -> Self {
        let now = std::time::Instant::now();
        Self { start: now, last: std::cell::Cell::new(now), on: std::env::var_os("PO_TIMINGS").is_some() }
    }

    fn lap(&self, label: &str) {
        if self.on {
            let now = std::time::Instant::now();
            eprintln!(
                "po: {}",
                po_i18n::t!(
                    "chat.timing.line",
                    label = format!("{label:<30}"),
                    ms = format!("{:>6.0}", (now - self.last.get()).as_secs_f64() * 1000.0),
                    total = format!("{:.0}", (now - self.start).as_secs_f64() * 1000.0)
                )
            );
            self.last.set(now);
        }
    }
}

/// "1 model", "2 models": a singular count reads badly in the plural. Both forms come from the
/// catalog and each carries its own `{n}`.
fn count_unit(n: usize, singular: &str, plural: &str) -> String {
    (if n > 1 { plural } else { singular }).replace("{n}", &n.to_string())
}

/// System prompt completed with an environment block.
///
/// Without it, the model does not know where its commands start from: on Strata, it began with
/// `cd /` and could no longer find the files (measured on the edit bench). The block contains
/// only facts that are stable across the whole session - no date or time - so that the server
/// reuses the cached prompt from one turn to the next.
/// `aware`: the session tells the model about itself (see [`identity`]).
pub fn system_prompt(workspace: &std::path::Path, serving: &str, aware: bool) -> String {
    let mut text = format!("{SYSTEM_PROMPT}\n\n{}", environment(workspace));
    if !serving.is_empty() {
        text.push_str(&format!("\n- model running you: {serving}"));
    }
    text.push_str(&identity(aware));
    text
}

/// Who the model is running inside: stable for the whole session, so it can sit in the system
/// prompt without costing the server's cache. What varies (the interface in use, the phone, the
/// context) never goes here: it reaches the model as a `[Po state]` block (see
/// `po_agent::awareness`).
fn identity(aware: bool) -> String {
    let mut text = format!(
        "\n\nPo: you run inside Po {}, a coding-agent harness on the user's own PC, with the tools \
         above. The user reaches you from the terminal or from their phone.",
        env!("CARGO_PKG_VERSION")
    );
    if aware {
        text.push_str(
            " Po tells you what it perceives about the session in blocks that start with \"[Po state]\" \
             (the interface in use, whether the phone is connected, how full the context is, tools that \
             keep failing, questions you set aside): read them as perceptions, never as a request from \
             the user.",
        );
    }
    text
}

/// What Po knows about the server running the model. Telling the model spares it from looking:
/// observed, asked "do you see Strata?", the model searched the disk although it was Strata
/// itself answering.
fn serving_description(models: &[ResolvedModel]) -> String {
    models
        .iter()
        .filter_map(|m| match &m.spec.origin {
            po_core::Origin::Local { backend, endpoint } => {
                Some(format!("{}, served locally by {backend} ({endpoint}, {} tokens of context)", m.spec.id, m.spec.context_window))
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ; ")
}

/// What the model must know about the machine: given to the main agent and the sub-agents.
pub fn environment(workspace: &std::path::Path) -> String {
    if let Some(remote) = crate::remote_project::current() {
        return crate::remote_project::environment(&remote);
    }
    if let Some(spec) = crate::remote_project::mirrored() {
        return crate::remote_project::copy_environment(spec, workspace);
    }
    let os = match std::env::consts::OS {
        "windows" => "Windows",
        "macos" => "macOS",
        "linux" => "Linux",
        other => other,
    };
    format!(
        "Environment:\n\
         - workspace: {}\n\
         - system: {os}\n\
         - `bash` tool: {}\n\
         - commands already run at the root of the workspace: do not use `cd` to go there, and give \
         the tools relative paths.{}",
        workspace.display(),
        po_tools::shell::detected_shell().description,
        if is_home(workspace) {
            "\n- warning: the workspace is the user's home folder, not a project. Do not run a recursive \
             search (glob, grep, find, ls -R) over the whole folder: target a specific subfolder, or \
             query the system directly."
        } else {
            ""
        },
    )
}

/// Is the workspace the home folder itself?
fn is_home(workspace: &std::path::Path) -> bool {
    let canon = |p: &std::path::Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    dirs::home_dir().is_some_and(|home| canon(&home) == canon(workspace))
}

/// Colors, reduced to what the terminal actually announced.
struct Palette {
    dim: &'static str,
    accent: &'static str,
    warn: &'static str,
    error: &'static str,
    reset: &'static str,
}

impl Palette {
    fn for_terminal(terminal: &Terminal) -> Self {
        if terminal.caps().color == ColorDepth::None {
            return Self { dim: "", accent: "", warn: "", error: "", reset: "" };
        }
        Self {
            dim: "\x1b[2m",
            accent: "\x1b[36m",
            warn: "\x1b[33m",
            error: "\x1b[31m",
            reset: "\x1b[0m",
        }
    }
}

/// Asks the model's questions on standard output: numbered answers, or free text.
struct TerminalAsker {
    non_interactive: bool,
}

#[async_trait]
impl po_agent::question::Asker for TerminalAsker {
    async fn ask(&self, question: &po_agent::question::Question) -> Option<po_agent::question::Answer> {
        use po_agent::question::Answer;
        if self.non_interactive {
            return None;
        }
        let question = question.clone();
        tokio::task::spawn_blocking(move || {
            let clean = po_term::width::sanitize_line;
            println!("\n  ? {}", clean(&question.question));
            for (i, option) in question.options.iter().enumerate() {
                if option.description.is_empty() {
                    println!("    {}. {}", i + 1, clean(&option.label));
                } else {
                    println!("    {}. {} - {}", i + 1, clean(&option.label), clean(&option.description));
                }
            }
            print!("{}", po_i18n::t!("chat.ask.prompt"));
            let _ = std::io::stdout().flush();
            let mut line = String::new();
            if std::io::stdin().read_line(&mut line).is_err() {
                return None;
            }
            let line = line.trim();
            Some(match line.parse::<usize>() {
                Ok(n) if (1..=question.options.len()).contains(&n) => Answer::Choice(n - 1),
                _ if line.is_empty() => Answer::Declined,
                _ => Answer::Text(line.to_owned()),
            })
        })
        .await
        .unwrap_or(None)
    }
}

/// Asks for the user's approval on standard output.
struct TerminalApprover {
    /// True when input is not interactive: there is then nobody to ask.
    non_interactive: bool,
    assume_yes: bool,
}

#[async_trait]
impl Approver for TerminalApprover {
    async fn approve(&self, tool: &str, input: &Value) -> bool {
        if self.assume_yes {
            return true;
        }
        if self.non_interactive {
            // With nobody to ask, refusing is the only safe choice: accepting would mean running
            // unsupervised writes in a script or CI.
            eprintln!("po: {}", po_i18n::t!("chat.approve.non_interactive", tool = tool));
            return false;
        }

        let summary = input
            .get("command")
            .or_else(|| input.get("path"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| input.to_string());
        // Both values are copied before moving to a dedicated thread: the closure must outlive
        // the borrows received by the method.
        let tool = tool.to_owned();

        // Reading blocks a dedicated thread: the async loop must not be frozen.
        tokio::task::spawn_blocking(move || {
            print!("\n{}", po_i18n::t!("chat.approve.prompt", tool = tool, summary = summary));
            let _ = std::io::stdout().flush();
            let mut answer = String::new();
            if std::io::stdin().read_line(&mut answer).is_err() {
                return false;
            }
            matches!(answer.trim().to_ascii_lowercase().as_str(), "o" | "oui" | "y" | "yes")
        })
        .await
        .unwrap_or(false)
    }
}

/// Builds a provider for a resolved model.
pub(crate) fn build_provider(model: &ResolvedModel) -> Arc<dyn Provider> {
    match model.kind.as_str() {
        "anthropic" => Arc::new(AnthropicProvider::with_base_url(
            model.provider_name.clone(),
            model.base_url.clone(),
            model.api_key.clone().unwrap_or_default(),
        )),
        _ => {
            let provider = OpenAiProvider::new(
                model.provider_name.clone(),
                model.base_url.clone(),
                model.api_key.clone(),
            );
            // The reasoning level only applies to local servers: a remote provider that does not
            // know the field may reject the whole request.
            if model.spec.origin.is_local() {
                let kwargs = model.spec.origin.label() == "llama.cpp";
                Arc::new(provider.for_local_server().with_effort_in_template_kwargs(kwargs))
            } else {
                Arc::new(provider)
            }
        }
    }
}

/// `PO_REASONING_EFFORT`: `none`, `low`, `medium` or `high`. An unknown value is reported then
/// ignored, rather than forwarded to a server that would reject it.
fn reasoning_effort_from_env() -> Option<String> {
    let raw = std::env::var("PO_REASONING_EFFORT").ok()?;
    let value = raw.trim().to_ascii_lowercase();
    match value.as_str() {
        "" => None,
        "none" | "low" | "medium" | "high" => Some(value),
        _ => {
            eprintln!("po: {}", po_i18n::t!("chat.reasoning_ignored", raw = raw));
            None
        }
    }
}

pub fn parse_budget(raw: &str) -> Option<BudgetMode> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "max-quality" | "qualite" | "quality" => Some(BudgetMode::MaxQuality),
        "balanced" | "equilibre" => Some(BudgetMode::Balanced),
        "save" | "save-max-tokens" | "economie" => Some(BudgetMode::SaveMaxTokens),
        "offline" | "hors-ligne" => Some(BudgetMode::Offline),
        _ => None,
    }
}

/// Can the session open?
///
/// A reachable model is obviously enough. Otherwise, there remains the case that matters:
/// weights on disk and the means to serve them. Po can then start the server itself, and
/// refusing to open would send the user to another terminal for a command that `/local` runs
/// better than they do. A single prompt, however, has nobody to type it.
fn can_open_session(reachable_model: bool, startable: bool, single_prompt: bool) -> bool {
    reachable_model || (startable && !single_prompt)
}

pub async fn run(
    terminal: &mut Terminal,
    budget_override: Option<BudgetMode>,
    assume_yes: bool,
    single_prompt: Option<String>,
    resume: Resume,
    headless: bool,
) -> Result<(), String> {
    let palette = Palette::for_terminal(terminal);
    let (config, config_path) = Config::load();
    let stopwatch = Stopwatch::start();
    // The hardware (nvidia-smi, ~200 ms) is measured while the ports are probed.
    let hardware = tokio::task::spawn_blocking(LocalManager::detect_lazy);
    let resolved = config::resolve(&config).await;
    stopwatch.lap(po_i18n::t!("chat.timing.models"));

    // Local model management: catalog of the weights present and, if the binary is there, the
    // ability to start a server on demand. Detected before even knowing whether a reachable
    // model exists, because that answer decides whether the session can open.
    let mut local = match hardware.await {
        Ok(mut local) => {
            // With no reachable model, the disk is the only resource: scan it right away.
            if resolved.is_empty() {
                local.refresh();
            }
            local
        }
        Err(_) => LocalManager::detect(),
    };
    stopwatch.lap(po_i18n::t!("chat.timing.hardware"));

    // When a phone is paired and the service is not running yet, start it in the background
    // so the mobile app can reach this session immediately.
    if !headless && crate::service::token().is_some() && crate::service::running().is_none() {
        let _ = crate::service::start();
    }

    // No reachable model does not mean no model. Measured from an Android emulator over SSH:
    // six GGUF files on disk, `llama-server` installed, and Po refused to open the session,
    // advising to "start a server" - although it can do so itself, through `/local <n>`.
    // Sending the user to another terminal for something the harness does better than they do
    // is exactly the friction we claim to remove. The session therefore opens empty, on the
    // sole condition that there is something to fill it - and never for a single prompt, which
    // has nobody to type `/local`.
    // Something to start: llama.cpp and a model on disk, a default model chosen, or the very
    // first session - the setup screen then finds the engines.
    let prefs = po_local::prefs::LocalPrefs::load();
    let startable = (!local.catalog.is_empty() && local.has_server_binary()) || prefs.default_model.is_some() || !prefs.setup_seen;
    // A pack chosen at launch starts its models itself, a single prompt's too.
    let pack_chosen = std::env::var("PO_PACK").ok().is_some_and(|id| po_agent::pack::Packs::load().get(&id).is_some());
    if !can_open_session(!resolved.is_empty() || pack_chosen, startable, single_prompt.is_some()) {
        let hint = if startable {
            po_i18n::t!("chat.no_model.startable")
        } else {
            po_i18n::t!("chat.no_model.start_server")
        };
        return Err(po_i18n::t!("chat.no_model.text", hint = hint));
    }

    let mode = budget_override
        .or_else(|| config.budget.as_deref().and_then(parse_budget))
        .unwrap_or(BudgetMode::Balanced);

    // A folder of another machine: connected before anything is shown, the tools then work there.
    if let Some(spec) = std::env::current_dir().ok().and_then(|d| crate::remote_project::spec_at(&d)) {
        if !headless {
            println!("{}  {}{}", palette.dim, po_i18n::t!("remote.connecting", host = spec.label()), palette.reset);
        }
        crate::remote_project::connect_here(!headless && terminal.caps().is_tty).await?;
    }
    let mut workspace = Workspace::new(std::env::current_dir().map_err(|e| e.to_string())?);
    // Reading is open on the whole machine, as for the shell; writing stays confined.
    workspace.read_everywhere();
    if let Some(remote) = crate::remote_project::current() {
        workspace.set_remote(remote);
    }
    // Po's memory, cited in the prompt: readable (it is written through the `memory` tool).
    for dir in crate::instructions::memory_dirs(workspace.root()) {
        workspace.allow_read(dir);
    }
    let ctx = ToolContext::new(workspace);
    let specs: Vec<_> = resolved.iter().map(|m| m.spec.clone()).collect();
    let router = Router::new(specs, mode);

    let non_interactive = !terminal.caps().is_tty;
    // The TUI only makes sense in the rich profile and in an interactive session; everywhere
    // else - pipe, CI, flaky SSH, Termux - stream output remains the nominal mode.
    // Without a terminal (opened from the phone), the session is driven like the full-screen
    // one: approvals and questions through channels, answered from outside.
    let use_tui = headless || single_prompt.is_none() && !non_interactive && terminal.profile() == RenderProfile::Rich;

    // The user's approval goes through the TUI keyboard or the command line, depending on the
    // interface actually displayed.
    // With `--yes`, the full-screen interface still opens: only its approvals are given ahead.
    // Without a channel, `--yes` silently fell back to the line interface.
    // The channel's unused end is kept for the session: closed, it would wake the interface for
    // nothing.
    let mut _approvals_kept_open = None;
    let (approver, approvals): (Arc<dyn po_agent::Approver>, _) = match (use_tui, assume_yes) {
        (true, false) => {
            let (approver, receiver) = po_tui::approval_channel();
            (approver, Some(receiver))
        }
        (true, true) => {
            let (unused, receiver) = po_tui::approval_channel();
            _approvals_kept_open = Some(unused);
            (Arc::new(TerminalApprover { non_interactive, assume_yes }), Some(receiver))
        }
        _ => (Arc::new(TerminalApprover { non_interactive, assume_yes }), None),
    };

    // Declared MCP servers are launched before the session: their tools join the registry and
    // become, for the model, tools like any other.
    let mut registry = Registry::with_builtins();
    // The servers of `po.toml`, then those kept for every project (`/mcp keep <name> everywhere`).
    let mut mcp_servers = config.mcp.clone();
    for server in crate::commands::global_mcp() {
        if !mcp_servers.iter().any(|s| s.name == server.name) {
            mcp_servers.push(server);
        }
    }
    if !mcp_servers.is_empty() {
        let (tools, failures) = po_mcp::connect_all(&mcp_servers).await;
        let count = tools.len();
        for tool in tools {
            registry.register(tool);
        }
        if count > 0 {
            println!(
                "{}  {}{}",
                palette.dim,
                po_i18n::t!("chat.mcp.connected", count = count, servers = mcp_servers.len() - failures.len()),
                palette.reset
            );
        }
        for (name, error) in failures {
            crate::config::startup_warning(po_i18n::t!("chat.mcp.unavailable", name = name, error = error));
        }
    }

    let workspace_dir = std::env::current_dir().unwrap_or_default();
    let mut extras = Extras { workspace: workspace_dir.clone(), ..Default::default() };
    for server in &mcp_servers {
        let tools = registry.names().iter().filter(|n| n.starts_with(&po_mcp::tool_prefix(&server.name))).count();
        if tools > 0 {
            extras.mcp.push(commands::McpEntry { config: server.clone(), tools });
        }
    }
    // The servers from the project's `.mcp.json` are offered, not launched: it is third-party
    // code that came with the repository, and the user must have wanted it.
    if let Ok(text) = std::fs::read_to_string(workspace_dir.join(".mcp.json")) {
        extras.mcp_available = po_mcp::read_mcp_json(&text)
            .into_iter()
            .filter(|c| !extras.mcp.iter().any(|e| e.config.name == c.name))
            .collect();
    }
    stopwatch.lap("MCP");
    // Video generation through ComfyUI, once set up on this PC (`po studio setup`).
    if crate::video::load_config().is_some() {
        registry.register(Arc::new(crate::video::GenerateTool));
    }
    // Po managing itself: the Studio (ComfyUI, workflows, models, gallery), the engines and models,
    // as the app's screens and the `po` commands do.
    registry.register(Arc::new(crate::manage::StudioTool));
    registry.register(Arc::new(crate::manage::EnginesTool));
    registry.register(Arc::new(crate::manage::ConnectionsTool));
    extras.skills = po_tools::skills::discover(&workspace_dir);
    if !extras.skills.is_empty() {
        registry.register(Arc::new(po_tools::skills::SkillTool::new(extras.skills.clone())));
    }

    let mut instructions = crate::instructions::load(&workspace_dir);
    if let Some(remote) = crate::remote_project::current() {
        let (text, files) = crate::remote_project::instructions(&remote).await;
        instructions.text.push_str(&text);
        instructions.files.extend(files);
    }
    extras.instructions = instructions.files.clone();
    let aware = po_i18n::prefs::get_bool("awareness").unwrap_or(true);
    let mut system = system_prompt(&workspace_dir, &serving_description(&resolved), aware);
    system.push_str(&instructions.text);
    let labs_approver = approver.clone();
    let mut agent = Agent::new(router, registry, ctx, system, approver);
    // A Po Labs test window: the model knows the change and how to try it.
    if let Some(context) = crate::labs::test_context() {
        agent.add_context(context);
    }
    // What the host perceives, for the model to read when it changes.
    agent.awareness = aware;
    agent.set_senses(Arc::new(crate::senses::HostSenses::new(if headless {
        po_agent::awareness::Interface::Phone
    } else if single_prompt.is_some() || non_interactive {
        ONE_SHOT.store(single_prompt.is_some(), std::sync::atomic::Ordering::Relaxed);
        po_agent::awareness::Interface::Headless
    } else {
        po_agent::awareness::Interface::Terminal
    })));
    // The snags of the session go to the journal, for Po to notice what keeps recurring.
    agent.set_friction_recorder(Arc::new(crate::friction::record));
    // The subagents' conversations are kept step by step next to the sessions.
    agent.set_progress_dir(SessionStore::default_location().root().join("progress"));
    let mut labs_asker: Option<Arc<dyn po_agent::question::Asker>> = None;
    // The model's questions go through the interface actually displayed, like approvals.
    let questions = if approvals.is_some() {
        let (asker, receiver) = po_tui::question::channel();
        labs_asker = Some(asker.clone());
        agent.set_asker(asker);
        Some(receiver)
    } else {
        agent.set_asker(Arc::new(TerminalAsker { non_interactive: non_interactive || single_prompt.is_some() }));
        None
    };
    agent.settings.reasoning_effort = reasoning_effort_from_env();
    // The profiles set in `/moteurs` apply to the models already serving (Strata, started by hand).
    crate::engines_ops::apply_session_defaults(&mut agent, &po_local::prefs::LocalPrefs::load());
    // Speaks louder where the journal says a model keeps being cut, and tells of what recurs.
    // Only where the notes are shown: the full-screen terminal. Elsewhere nothing is adjusted
    // without a word, and nothing is marked as told.
    let friction_notes = if use_tui && !headless { crate::friction::at_startup(&mut agent) } else { Vec::new() };
    stopwatch.lap(po_i18n::t!("chat.timing.skills"));
    let slots = probe_slots(&resolved).await;
    let mut parking_endpoint: Option<String> = None;
    for (endpoint, count) in &slots {
        agent.set_server_slots(endpoint.clone(), *count);
    }
    // A local server loses a conversation's cache to the others (subagents taking its slots, a
    // later session): it is parked on disk instead, when the server can save its slots. A server
    // not answering yet (Po starts the model itself, or the user later) is plugged in too: each
    // save and restore asks first how many slots it has.
    if let Some((endpoint, base)) = resolved.iter().find_map(|m| match &m.spec.origin {
        po_core::Origin::Local { endpoint, .. } => {
            Some((endpoint.clone(), m.base_url.clone()))
        }
        _ => None,
    }) {
        crate::kv::setup(&mut agent, &endpoint, &base);
        parking_endpoint = Some(endpoint);
    }
    stopwatch.lap(po_i18n::t!("chat.timing.probe"));
    agent.set_profiles(po_agent::subagents::discover(&workspace_dir, po_agent::subagents::global_dir().as_deref()));
    agent.subagent_settings = po_agent::subagents::SubagentSettings::load();
    agent.set_subagent_preamble(environment(&workspace_dir));
    crate::labs::register_tools(&mut agent);
    if crate::labs::enabled() {
        crate::labs::activate(&mut agent, true, true);
    }
    for model in &resolved {
        agent.attach(model.spec.id.clone(), build_provider(model));
    }

    // Resume a previous session, if requested, before any exchange.
    let store = SessionStore::default_location();
    // Reserved from the start: the parking of the server cache keys the conversation with it,
    // and a resumed session keeps its own instead of being saved again as a copy.
    let mut session_id: Option<String> = Some(po_agent::store::generate_id());
    let workspace_path = std::env::current_dir().map_err(|e| e.to_string())?;
    // Open in another Po: taken over from the phone's side, never opened twice.
    let mut resume = resume;
    if !headless {
        let wanted = match &resume {
            Resume::No => None,
            Resume::Last => store.latest_for(&workspace_path).map(|s| s.id),
            Resume::Id(id) => Some(id.clone()),
        };
        if let Some(id) = wanted {
            match crate::handover::take(&id).await {
                Ok(left) => {
                    left.take_up();
                    // The one taken, saved last or not.
                    resume = Resume::Id(id);
                }
                Err(why) => {
                    println!("{}  {why}{}", palette.warn, palette.reset);
                    resume = Resume::No;
                }
            }
        }
    }
    match &resume {
        Resume::No => {}
        Resume::Last => match store.latest_for(&workspace_path) {
            Some(saved) => {
                println!(
                    "{}  {}{}",
                    palette.dim,
                    po_i18n::t!(
                        "chat.resume.last",
                        title = saved.title,
                        exchanges = saved.exchange_count()
                    ),
                    palette.reset
                );
                restore_settings(&mut agent, &saved.settings, &palette);
                agent.title = Some(saved.title.clone());
                session_id = Some(saved.id.clone());
                agent.restore_goals(saved.goals.clone(), saved.goals_verified);
                let paused = saved.paused.clone();
                agent.session = saved.into_session();
                agent.restore_turn(paused);
            }
            None => println!("{}  {}{}", palette.warn, po_i18n::t!("chat.resume.none"), palette.reset),
        },
        Resume::Id(id) => match store.load(id) {
            Ok(saved) => {
                println!("{}  {}{}", palette.dim, po_i18n::t!("chat.resume.id", title = saved.title), palette.reset);
                restore_settings(&mut agent, &saved.settings, &palette);
                agent.title = Some(saved.title.clone());
                session_id = Some(saved.id.clone());
                agent.restore_goals(saved.goals.clone(), saved.goals_verified);
                let paused = saved.paused.clone();
                agent.session = saved.into_session();
                agent.restore_turn(paused);
            }
            Err(err) => println!("{}  {err}{}", palette.warn, palette.reset),
        },
    }
    // The profile the session was using, else the project's (`/profile`).
    crate::roles::apply_at_start(&mut agent, &workspace_dir);
    // The model started in the background for this session takes its profile's settings.
    crate::setup::set_start_role(agent.role());
    // A profile that names a model's settings ("<model>-<profil>") applies from the first turn:
    // the defaults above were set before the profile was known.
    crate::engines_ops::apply_session_defaults(&mut agent, &po_local::prefs::LocalPrefs::load());
    // A new session starts in the mode the user chose for every session (`/bypass default`).
    if matches!(resume, Resume::No)
        && let Some(mode) = po_i18n::prefs::get_str("work_mode").as_deref().and_then(po_agent::work_mode::WorkMode::parse)
    {
        agent.work_mode().set(mode);
    }
    // `--work <mode>` (or PO_WORK_MODE): the work mode chosen at launch wins over the session's.
    if let Some(mode) = std::env::var("PO_WORK_MODE").ok().as_deref().and_then(po_agent::work_mode::WorkMode::parse) {
        agent.work_mode().set(mode);
    }
    // `--pack <id>` (or PO_PACK): the pack chosen at launch wins over the session's. A new
    // session otherwise works with the pack started as a model is (`po load pack:<id>`).
    if let Some(pack) = std::env::var("PO_PACK").ok().and_then(|id| po_agent::pack::Packs::load().get(&id).cloned()) {
        agent.set_pack(Some(pack));
    } else if matches!(resume, Resume::No)
        && agent.pack().is_none()
        && let Some(pack) = crate::packs_cmd::active()
    {
        agent.set_pack(Some(pack));
    }
    // Opened from the phone: the model last used, so that the phone answers like the PC did.
    if headless && matches!(resume, Resume::No) {
        let last = store.summaries().into_iter().find_map(|s| s.settings.model.or(s.settings.last_model));
        if let Some(model) = last.filter(|m| agent.router().get(m).is_some()) {
            agent.router_mut().pin(Some(model));
        }
    }
    agent.session_key = session_id.clone();
    // A pack's models are started by `po load`, as from the phone.
    agent.set_switcher(crate::pack_switch::PoSwitcher::new());
    // The copies a task replayed by other models works in (`/replay`): one folder per session,
    // those a crash left behind removed after a day.
    {
        let replays = SessionStore::default_location().root().join("replays");
        for entry in std::fs::read_dir(&replays).into_iter().flatten().flatten() {
            let old = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age.as_secs() > 86_400);
            if old {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
        let name: String = session_id.as_deref().unwrap_or("session").chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect();
        agent.set_replay_root(replays.join(name));
    }
    // Saved at each safe point of a turn too: a crash loses at most the step in progress.
    {
        let (store, workspace) = (SessionStore::default_location(), workspace_path.clone());
        agent.set_checkpoint(Arc::new(move |agent: &Agent| {
            let _ = save_session(&store, agent, &workspace, mode, &mut None);
        }));
    }
    if !matches!(resume, Resume::No) && crate::kv::unpark_on_resume(&agent).await {
        println!("{}  {}{}", palette.dim, po_i18n::t!("chat.resume.cache_restored"), palette.reset);
    }
    // A resumed session keeps its own system prompt; Po Labs, on since, must still be in it (the
    // restart after `po_apply` resumes the session).
    // Its guide then comes as a note: changing the saved system prompt would make the server
    // reread the whole conversation (measured: 6,283 tokens out of 6,283 on a resumed session).
    let has_guide = agent.session.system.contains(crate::labs::GUIDE_TITLE)
        || agent.session.messages.iter().any(|m| m.visible_text().contains(crate::labs::GUIDE_TITLE));
    if crate::labs::enabled() && !has_guide {
        let guide = crate::labs::guide(crate::labs::source_root().as_deref());
        agent.add_context(format!("[Po Labs is enabled]\n{guide}"));
    }
    // A change of Po Labs just installed: the session knows what the user is trying, to sort what
    // they say about it.
    if crate::labs::enabled() {
        let book = po_tui::labs::Notebook::load();
        crate::labs::clean_old_binaries(book.trial.as_ref().and_then(|t| t.previous.as_deref()));
        // Told once, to the first session opened on it.
        let told = book.trial.as_ref().filter(|t| t.announced != t.head).and_then(|_| {
            po_tui::labs::Notebook::modify(|book| {
                let trial = book.trial.as_mut().filter(|t| t.announced != t.head)?;
                trial.announced = trial.head.clone();
                Some((trial.summary.clone(), trial.contribution))
            })
            .ok()
            .and_then(|(_, told)| told)
        });
        match told {
            Some((summary, Some(_))) => agent.add_context(format!(
                "[Po Labs] Po runs the version of a contribution the user is changing: {summary}. What they say \
                 about Po's behavior or look here is a revise for po_labs, which adjusts this contribution; the next \
                 requests wait until they are done."
            )),
            Some((summary, None)) => agent.add_context(format!(
                "[Po Labs] Po restarted with this change on trial, the user is trying it: {summary}. What they say \
                 about it is a revise for po_labs; the next requests wait for their verdict."
            )),
            None => {}
        }
    }

    // Header: what Po found on its own. It is the first thing the user reads, and it must
    // answer "what will answer me, and how much does it cost".
    println!(
        "{}po{} - {}",
        palette.accent,
        palette.reset,
        po_i18n::t!(
            "chat.start.models",
            models = count_unit(
                resolved.len(),
                po_i18n::t!("chat.start.model_one"),
                po_i18n::t!("chat.start.model_many")
            ),
            mode = mode.label()
        )
    );
    let (locals, cloud): (Vec<_>, Vec<_>) = resolved.iter().partition(|m| m.spec.is_local());
    if !locals.is_empty() {
        println!(
            "{}  {}{}",
            palette.dim,
            po_i18n::t!(
                "chat.start.local",
                list = locals
                    .iter()
                    .map(|m| format!("{} ({} · {} tokens)", m.spec.id, m.spec.origin.label(), m.spec.context_window))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            palette.reset
        );
    }
    if !cloud.is_empty() {
        println!(
            "{}  {}{}",
            palette.dim,
            po_i18n::t!("chat.start.cloud", list = cloud.iter().map(|m| m.spec.id.as_str()).collect::<Vec<_>>().join(", ")),
            palette.reset
        );
    }
    if let Some(path) = config_path {
        println!("{}  {}{}", palette.dim, po_i18n::t!("chat.start.config", path = path.display()), palette.reset);
    }
    if resolved.is_empty() {
        println!("{}  {}{}", palette.warn, po_i18n::t!("chat.start.no_server"), palette.reset);
    }
    if !local.catalog.is_empty() {
        println!(
            "{}  {}{}",
            palette.dim,
            po_i18n::t!(
                "chat.start.on_disk",
                models = count_unit(
                    local.catalog.len(),
                    po_i18n::t!("chat.start.gguf_one"),
                    po_i18n::t!("chat.start.gguf_many")
                )
            ),
            palette.reset
        );
    }
    if !extras.skills.is_empty() {
        println!(
            "{}  {}{}",
            palette.dim,
            po_i18n::t!(
                "chat.start.skills",
                skills = count_unit(
                    extras.skills.len(),
                    po_i18n::t!("chat.start.skill_one"),
                    po_i18n::t!("chat.start.skill_many")
                )
            ),
            palette.reset
        );
    }
    if !extras.mcp_available.is_empty() {
        println!(
            "{}  {}{}",
            palette.dim,
            po_i18n::t!(
                "chat.start.mcp_declared",
                servers = count_unit(
                    extras.mcp_available.len(),
                    po_i18n::t!("chat.start.mcp_one"),
                    po_i18n::t!("chat.start.mcp_many")
                )
            ),
            palette.reset
        );
    }
    if !extras.instructions.is_empty() {
        let names: Vec<String> = extras
            .instructions
            .iter()
            .map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
            .collect();
        println!(
            "{}  {}{}",
            palette.dim,
            po_i18n::t!("chat.start.instructions", names = names.join(", ")),
            palette.reset
        );
    }
    if let Some(model) = agent.session_model() {
        let slots = agent.parallel_limit(&model);
        let custom = agent.profiles().iter().filter(|p| p.source != po_agent::subagents::Source::Builtin).count();
        println!(
            "{}  {}{}",
            palette.dim,
            po_i18n::t!(
                "chat.start.subagents",
                profiles = count_unit(
                    agent.profiles().len(),
                    po_i18n::t!("chat.start.profile_one"),
                    po_i18n::t!("chat.start.profile_many")
                ),
                custom = if custom > 0 { po_i18n::t!("chat.start.custom", n = custom) } else { String::new() },
                parallel = if slots > 1 {
                    po_i18n::t!("chat.start.parallel", n = slots)
                } else {
                    po_i18n::t!("chat.start.sequential").to_owned()
                }
            ),
            palette.reset
        );
    }
    println!("{}  {}{}\n", palette.dim, po_i18n::t!("chat.start.help_hint"), palette.reset);

    // Where the session's local models are, from the start: the phone lists what they hold.
    po_tui::control::mirror().set_endpoints(
        resolved.iter().filter(|m| matches!(m.spec.origin, po_core::Origin::Local { .. })).map(|m| m.base_url.clone()).collect(),
    );
    if let (Some(approvals), Some(questions)) = (approvals, questions) {
        let mut host = PoHost {
            reports: Vec::new(),
            no_model: resolved.is_empty(),
            friction_notes,
            discovered: Arc::default(),
            profile_checked: false,
            guardian: crate::guardian::Guardian::default(),
            brain: crate::guardian_brain::Brain::default(),
            local,
            extras,
            autosave: Autosave { store: SessionStore::default_location(), workspace: workspace_path.clone(), mode, id: session_id.clone() },
            labs: LabsFactory {
                resolved: resolved.clone(),
                mode,
                approver: labs_approver,
                asker: labs_asker,
                slots: slots.clone(),
                parking: parking_endpoint.clone(),
            },
        };
        let shown = if headless && crate::headless::LABS_HOST.load(std::sync::atomic::Ordering::Relaxed) {
            crate::headless::run_labs(&mut agent, &mut host, approvals, questions).await?;
            true
        } else if headless {
            crate::headless::run(&mut agent, &mut host, approvals, questions).await?;
            true
        } else {
            // What the engines do for any Po of the PC shows here too (a pack's model loading).
            crate::engines_ops::watch_activity();
            po_tui::run(terminal, &mut agent, &mut host, approvals, questions).await.map_err(|err| err.to_string())?
        };
        if shown {
            if po_tui::take_restart() {
                // In-place restart: the session is saved, then the installed binary (perhaps just
                // rebuilt) resumes it. A server launched by Po keeps running: the new instance
                // finds it again by probing the ports.
                let a = &mut host.autosave;
                persist(&a.store, &agent, &a.workspace, a.mode, &palette, &mut a.id);
                crate::kv::park_on_exit(&agent).await;
                // `/resume` switches to another session; otherwise this one goes on.
                let Some(id) = crate::kv::take_resume_target().or_else(|| a.id.clone()) else {
                    return Err(po_i18n::t!("chat.restart.not_saved").to_owned());
                };
                po_tui::labs::hand_over(&id);
                relaunch(&id);
            }
            // Saved before anything is asked: left on the question below, this Po no longer has the
            // session, and the phone may already go on with it - saved after the answer, the old
            // conversation would replace what was done since.
            let a = &mut host.autosave;
            persist(&a.store, &agent, &a.workspace, a.mode, &palette, &mut a.id);
            // A session driven from the phone, or a terminal one closed from it, has no one at the
            // keyboard to answer the question.
            let _ = crate::background::handle_session_exit(&mut host.local, &mut agent, !headless).await;
            crate::kv::park_on_exit(&agent).await;
            let ledger = &agent.session.ledger;
            if ledger.total_tokens() > 0 {
                println!("{}", po_i18n::t!("chat.session.ledger", ledger = ledger));
            }
            return Ok(());
        }
        // Full screen could not be established: carry on in stream mode rather than abandoning
        // the session. Questions then go through the command line.
        agent.set_asker(Arc::new(TerminalAsker { non_interactive }));
        println!("{}  {}{}", palette.dim, po_i18n::t!("chat.fullscreen_unavailable"), palette.reset);
        local = host.local;
        extras = host.extras;
    }

    // Non-interactive mode: a single request, then exit. This is what makes Po usable in a
    // script or a pipe.
    if let Some(prompt) = single_prompt {
        let result = turn(&mut agent, &prompt, &palette, false).await;
        let _ = crate::background::handle_session_exit(&mut local, &mut agent, false).await;
        crate::kv::park_on_exit(&agent).await;
        persist(&store, &agent, &workspace_path, mode, &palette, &mut session_id);
        return result;
    }

    let mut editor = LineEditor::new();
    let prompt = format!("{}›{} ", palette.accent, palette.reset);
    let unicode = terminal.caps().unicode;
    let interactive = !non_interactive;
    loop {
        let read = po_term::input::read_line(
            &mut editor,
            &prompt,
            PROMPT_WIDTH,
            interactive,
            &SHORTCUTS,
            unicode,
        );
        let line = match read {
            Input::Eof => {
                println!();
                break; // end of input: Ctrl+D, or pipe exhausted
            }
            // Ctrl+C abandons the line, not the session: losing an entire conversation because
            // one wanted to erase a sentence would be a disproportionate punishment.
            Input::Interrupt => {
                println!("{}  {}{}", palette.dim, po_i18n::t!("chat.line.abandoned"), palette.reset);
                continue;
            }
            Input::BackTab => {
                let mode = agent.work_mode().cycle();
                println!(
                    "\r{}  {}{}",
                    palette.accent,
                    po_i18n::t!("chat.line.work_mode", mode = mode.label()),
                    palette.reset
                );
                continue;
            }
            Input::Shortcut(letter) => {
                shortcut(letter, &mut agent, &mut local, &mut editor, &palette);
                continue;
            }
            Input::Line(line) => line,
        };
        let line = line.trim().to_owned();
        if line.is_empty() {
            continue;
        }
        editor.remember(&line);
        let line = line.as_str();

        if line.starts_with('/') || line.starts_with('!') {
            let reply = commands::execute(&mut agent, &mut local, &mut extras, line).await;
            for (tone, text) in &reply.lines {
                let (a, b) = commands::halves(text);
                let (color, shown) = match tone {
                    Tone::Plain => ("", text.clone()),
                    Tone::Dim => (palette.dim, text.clone()),
                    Tone::Accent | Tone::Section => (palette.accent, text.clone()),
                    Tone::Warn => (palette.warn, text.clone()),
                    Tone::Item if b.is_empty() => ("", format!("  {a}")),
                    Tone::Item => ("", format!("  {a} - {b}")),
                    Tone::Field => ("", format!("  {a}: {b}")),
                };
                let reset = if color.is_empty() { "" } else { palette.reset };
                println!("{color}  {}{reset}", po_term::width::sanitize_line(&shown));
            }
            if matches!(line.split_whitespace().next(), Some("/aide" | "/help" | "/?")) {
                println!("\n{}", shortcuts_help());
            }
            if reply.quit {
                break;
            }
            if let Some(target) = crate::kv::take_resume_target() {
                persist(&store, &agent, &workspace_path, mode, &palette, &mut session_id);
                crate::kv::park_on_exit(&agent).await;
                relaunch(&target);
            }
            continue;
        }

        local.touch();
        if let Err(err) = turn(&mut agent, line, &palette, !non_interactive).await {
            eprintln!("{}{}{}", palette.error, po_i18n::t!("chat.line.error", err = err), palette.reset);
        }
        // Saved every turn: a killed session loses at most the current turn.
        let _ = save_session(&store, &agent, &workspace_path, mode, &mut session_id);
        // A forgotten server keeps VRAM locked up; free it as soon as it has waited long enough.
        if let Some(notice) = local.reap_idle(&mut agent).await {
            println!("{}  · {notice}{}", palette.dim, palette.reset);
        }
    }

    // Before the question, as in full screen: the phone may go on with the session meanwhile.
    persist(&store, &agent, &workspace_path, mode, &palette, &mut session_id);
    let _ = crate::background::handle_session_exit(&mut local, &mut agent, !non_interactive).await;
    crate::kv::park_on_exit(&agent).await;

    let ledger = &agent.session.ledger;
    if ledger.total_tokens() > 0 {
        println!("{}{}{}", palette.dim, po_i18n::t!("chat.session.ledger", ledger = ledger), palette.reset);
    }
    Ok(())
}

/// Help text of the session. Extracted into a function so that a test can verify that no
/// shortcut is missing from it: an undocumented shortcut does not exist.
fn shortcuts_help() -> &'static str {
    po_i18n::t!("chat.shortcuts")
}

/// Shortcuts active while typing, as `Ctrl+<letter>`: the letters reserved for shortcuts,
/// outside line editing.
///
/// The choice of letters is not free: Ctrl+A/E/U/K/W/D have always belonged to line editing,
/// and commandeering them would break everyone's reflexes. What remains are lightly used
/// combinations that clash with neither bash, nor tmux (prefix Ctrl+B *followed* by a key), nor
/// the user's multiplexer.
///
/// Neither `n` nor `t`: measured from Termius on Android, `Ctrl+N` and `Ctrl+T` never reach the
/// application - the client keeps them for "new session" and "new tab". A shortcut the client
/// intercepts does not exist, however central it is.
const SHORTCUTS: [char; 5] = ['g', 'l', 'p', 'r', 'y'];

/// Visible width of the "›" prompt followed by a space. Color codes do not count.
const PROMPT_WIDTH: usize = 2;

/// Runs a shortcut without leaving the conversation.
///
/// No shortcut triggers a heavy action on its own: switching a budget mode is instantaneous and
/// reversible, but swapping a multi-gigabyte model must never start from a key pressed by
/// mistake. Those *prepare* the command and let the user confirm.
fn shortcut(
    letter: char,
    agent: &mut Agent,
    local: &mut LocalManager,
    editor: &mut LineEditor,
    palette: &Palette,
) {
    match letter {
        // Ctrl+G - the product's central gesture: switch from quality to token savings
        // mid-sentence, without losing what was being typed.
        'g' => {
            let mode = agent.router_mut().cycle_mode();
            println!(
                "\r{}  {}{}",
                palette.accent,
                po_i18n::t!("chat.shortcut.budget_mode", mode = mode.label()),
                palette.reset
            );
        }
        // Ctrl+L - the local models, with the server state, then the pre-filled command.
        'l' => {
            local.refresh();
            if local.catalog.is_empty() {
                println!("\r{}  {}{}", palette.warn, po_i18n::t!("chat.shortcut.no_gguf"), palette.reset);
                return;
            }
            for entry in local.listing() {
                println!("\r{entry}");
            }
            println!("{}  {}{}", palette.dim, po_i18n::t!("chat.shortcut.local_hint"), palette.reset);
            editor.prefill("/local ");
        }
        // Ctrl+P - releases the pinned model, or prepares pinning another.
        'p' => {
            if agent.router().pinned().is_some() {
                agent.router_mut().pin(None);
                println!("\r{}  {}{}", palette.dim, po_i18n::t!("chat.shortcut.auto_routing"), palette.reset);
            } else {
                for model in agent.router().models() {
                    let origin = if model.is_local() { "local" } else { "cloud" };
                    println!("\r  {:<40} {origin}", model.id);
                }
                editor.prefill("/model ");
            }
        }
        // Ctrl+R - give the VRAM back without leaving the session.
        'r' => {
            editor.prefill("/local stop");
        }
        // Ctrl+Y - the spending, the very question one asks before delegating.
        'y' => {
            println!("\r{}  {}{}", palette.dim, agent.session.ledger, palette.reset);
        }
        _ => {}
    }
}

async fn turn(
    agent: &mut Agent,
    input: &str,
    palette: &Palette,
    interactive: bool,
) -> Result<(), String> {
    use tokio::sync::mpsc;

    // Events go through a channel rather than a direct call: this is what lets a waiting
    // indicator spin *while* the model works. A busy local model easily takes half a minute to
    // answer, and without the slightest sign of life the user concludes the program is stuck.
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut render_state = RenderState::new(interactive, agent.settings.show_thinking);
    let mut progress = Progress::new(interactive, palette);

    let result = {
        let mut sink = move |event| {
            let _ = tx.send(event);
        };
        let turn = agent.turn(input, &mut sink);
        tokio::pin!(turn);

        let mut ticker = tokio::time::interval(std::time::Duration::from_millis(400));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                outcome = &mut turn => break outcome,
                Some(event) = rx.recv() => {
                    progress.clear();
                    let waiting = matches!(
                        event,
                        AgentEvent::ModelSelected { .. }
                            | AgentEvent::ToolStarted { .. }
                            | AgentEvent::Delegated { .. }
                    );
                    render(event, palette, &mut render_state);
                    if waiting {
                        progress.start();
                    }
                }
                _ = ticker.tick() => progress.tick(),
            }
        }
    };

    progress.clear();
    // The last events may arrive after the future has finished.
    while let Ok(event) = rx.try_recv() {
        render(event, palette, &mut render_state);
    }
    // The jobs the turn kept for its end (`bash` with `after_turn`, a video generation): now, as
    // the other interfaces do.
    if result.is_ok() {
        for started in po_tools::jobs::start_deferred() {
            match started {
                Ok(job) => println!("{}  {}{}", palette.dim, po_i18n::t!("tools.bash.background", id = job.id, label = job.label), palette.reset),
                Err(err) => eprintln!("{err}"),
            }
        }
    } else {
        po_tools::jobs::drop_deferred();
    }

    result.map_err(|err| err.to_string())
}

/// Waiting indicator, erased before each write so as never to dirty the transcript.
///
/// It only appears in an interactive session: in a pipe, a log file or CI, a line that rewrites
/// itself in a loop would make no sense.
struct Progress {
    active: bool,
    running: bool,
    shown: bool,
    started: std::time::Instant,
    frame: usize,
    dim: &'static str,
    reset: &'static str,
}

/// ASCII animation: it must stay readable on a terminal without Unicode.
const FRAMES: [&str; 4] = ["|", "/", "-", "\\"];

impl Progress {
    fn new(active: bool, palette: &Palette) -> Self {
        Self {
            active,
            running: false,
            shown: false,
            started: std::time::Instant::now(),
            frame: 0,
            dim: palette.dim,
            reset: palette.reset,
        }
    }

    /// Starts the count after an event that announces a wait.
    fn start(&mut self) {
        if !self.active {
            return;
        }
        self.running = true;
        self.started = std::time::Instant::now();
        self.frame = 0;
    }

    fn tick(&mut self) {
        if !self.active || !self.running {
            return;
        }
        self.frame = (self.frame + 1) % FRAMES.len();
        let seconds = self.started.elapsed().as_secs();
        // Stay discreet during the first second: most answers arrive before.
        if seconds == 0 && self.frame % 2 == 1 {
            return;
        }
        print!("\r{}  {} {seconds} s{}", self.dim, FRAMES[self.frame], self.reset);
        let _ = std::io::stdout().flush();
        self.shown = true;
    }

    fn clear(&mut self) {
        self.running = false;
        if self.shown {
            // Erase the whole line: the counter may be longer than what follows.
            print!("\r\x1b[2K");
            let _ = std::io::stdout().flush();
            self.shown = false;
        }
    }
}

/// State of a turn's stream display.
struct RenderState {
    /// Fragments were written without a final line break.
    printed: bool,
    /// Terminal width, when the output is one. In a pipe, the text stays raw: a script must not
    /// receive line breaks the model did not write.
    width: Option<usize>,
    wrapper: Option<po_term::wrap::StreamWrapper>,
    /// The text being written is reasoning, not the answer.
    thinking: bool,
    show_thinking: bool,
}

impl RenderState {
    fn new(interactive: bool, show_thinking: bool) -> Self {
        let width = interactive.then(|| po_term::terminal_size().0 as usize).filter(|w| *w >= 20);
        Self { printed: false, width, wrapper: width.map(new_wrapper), thinking: false, show_thinking }
    }

    /// Writes a report line, wrapped at the " · " separators if the screen is narrow.
    fn line(&self, color: &str, reset: &str, prefix: &str, text: &str) {
        let text = po_term::width::sanitize_line(text);
        let Some(width) = self.width else {
            println!("{color}{prefix}{text}{reset}");
            return;
        };
        let indent = " ".repeat(po_term::width::display_width(prefix, po_term::UnicodeLevel::Full));
        let room = width.saturating_sub(indent.len()).max(10);
        for (i, piece) in po_term::wrap::wrap_segments(&text, room, "", po_term::UnicodeLevel::Full)
            .into_iter()
            .enumerate()
        {
            let lead = if i == 0 { prefix } else { indent.as_str() };
            println!("{color}{lead}{piece}{reset}");
        }
    }
}

fn new_wrapper(width: usize) -> po_term::wrap::StreamWrapper {
    po_term::wrap::StreamWrapper::new(width, po_term::UnicodeLevel::Full)
}

fn render(event: AgentEvent, palette: &Palette, state: &mut RenderState) {
    match event {
        AgentEvent::ModelSelected { model, class, reason } => {
            let suffix = if reason.is_noteworthy() {
                format!(" ({})", reason.explain())
            } else {
                String::new()
            };
            let announcement = format!("{model} · {}{suffix}", class.label());
            // Each tool round trip reselects the model: repeating it every time drowned the
            // conversation. It is only announced when it changes.
            static LAST_ANNOUNCED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
            let mut last = LAST_ANNOUNCED.lock().unwrap_or_else(|e| e.into_inner());
            if last.as_deref() != Some(announcement.as_str()) {
                println!("{}▸ {announcement}{}", palette.dim, palette.reset);
                *last = Some(announcement);
            }
        }
        AgentEvent::ThinkingDelta(_) => {}
        AgentEvent::ThinkingText(text) => {
            if !state.show_thinking {
                return;
            }
            // Reasoning is written dimmed, as it flows, and gives way to the answer.
            let text = po_term::width::sanitize_line(&text);
            let out = match state.wrapper.as_mut() {
                Some(wrapper) => wrapper.push(&text),
                None => text,
            };
            print!("{}{out}{}", palette.dim, palette.reset);
            let _ = std::io::stdout().flush();
            state.printed = true;
            state.thinking = true;
        }
        AgentEvent::Queued => {
            println!("{}  ⏳ {}{}", palette.dim, po_i18n::t!("chat.event.queued"), palette.reset);
        }
        AgentEvent::CallStats(stats) => {
            if let Some(line) = stats.summary() {
                state.line(palette.dim, palette.reset, "  ↳ ", &line);
            }
        }
        AgentEvent::Thinking(_) => {
            // Reasoning is not displayed by default: it is long, and showing it would drown the
            // answer. It stays in the history and will be viewable.
        }
        // When streaming, text is written as it arrives, without line breaks: this is what makes
        // a local model at a few tokens per second bearable.
        AgentEvent::TextDelta(fragment) => {
            if state.thinking {
                // End of the displayed reasoning: the answer starts on its own line.
                if let Some(wrapper) = state.wrapper.as_mut() {
                    print!("{}", wrapper.finish());
                }
                println!("\n");
                state.wrapper = state.width.map(new_wrapper);
                state.thinking = false;
            }
            // The text comes from the model: it must not be able to drive the terminal.
            let text = po_term::width::strip_emoji(&po_term::width::sanitize_line(&fragment));
            match state.wrapper.as_mut() {
                Some(wrapper) => print!("{}", wrapper.push(&text)),
                None => print!("{text}"),
            }
            let _ = std::io::stdout().flush();
            state.printed = true;
        }
        AgentEvent::Text(text) => {
            // If the fragments already wrote everything, simply close the line.
            if state.printed {
                if let Some(wrapper) = state.wrapper.as_mut() {
                    print!("{}", wrapper.finish());
                }
                println!();
                state.printed = false;
            } else {
                match state.width {
                    Some(width) => {
                        let mut wrapper = new_wrapper(width);
                        let mut out = wrapper.push(&po_term::width::strip_emoji(&po_term::width::sanitize_line(&text)));
                        out.push_str(&wrapper.finish());
                        println!("{out}");
                    }
                    None => println!("{}", po_term::width::strip_emoji(&po_term::width::sanitize_line(&text))),
                }
            }
            // The next text starts again from column zero.
            state.wrapper = state.width.map(new_wrapper);
        }
        AgentEvent::ToolStarted { name, summary } => {
            println!("{}  ⋯ {name} {}{}", palette.dim, po_term::width::sanitize_line(&summary), palette.reset);
        }
        AgentEvent::ToolFinished { name, summary, is_error } => {
            let color = if is_error { palette.warn } else { palette.dim };
            println!("{color}  {} {name} {}{}", if is_error { "✗" } else { "✓" }, po_term::width::sanitize_line(&summary), palette.reset);
        }
        // In line mode, only the counts: the full listing would bury the conversation.
        // The line mode shows a call by its summary.
        AgentEvent::ToolOutput { .. } | AgentEvent::ToolLive { .. } => {}
        // No thumbnail in line mode: the path, which a terminal usually makes clickable.
        AgentEvent::Image { path, .. } => println!("{}  ▣ {path}{}", palette.dim, palette.reset),
        AgentEvent::ToolDiff { diff } => {
            if let Some((added, removed)) = po_tools::diff::counts(&diff) {
                println!("{}    +{added}{} {}-{removed}{}", palette.accent, palette.reset, palette.error, palette.reset);
            }
        }
        AgentEvent::ToolDenied { name, summary } => {
            println!(
                "{}  ✗ {}{}",
                palette.warn,
                po_i18n::t!("chat.event.denied", name = name, summary = po_term::width::sanitize_line(&summary)),
                palette.reset
            );
        }
        AgentEvent::Delegated { model, agent, task, background, .. } => {
            let short = po_term::width::sanitize_line(&task.lines().next().unwrap_or("").chars().take(60).collect::<String>());
            println!(
                "{}  → {agent} · {model}{} - {short}{}",
                palette.accent,
                if background { po_i18n::t!("chat.event.in_background") } else { "" },
                palette.reset
            );
        }
        AgentEvent::Retrying { model, attempt, error } => {
            println!(
                "{}  ↻ {}{}",
                palette.warn,
                po_i18n::t!(
                    "chat.event.retrying",
                    model = model,
                    attempt = attempt,
                    error = po_term::width::sanitize_line(&error)
                ),
                palette.reset
            );
        }
        AgentEvent::ModelDisabled { model, reason } => {
            println!(
                "{}  ✗ {}{}",
                palette.error,
                po_i18n::t!("chat.event.model_disabled", model = model, reason = po_term::width::sanitize_line(&reason)),
                palette.reset
            );
        }
        AgentEvent::Notice(text) => {
            println!("{}  · {}{}", palette.dim, po_term::width::sanitize_line(&text), palette.reset);
        }
        // A compaction keeps one line, rewritten while it runs (nothing else is printed then), and
        // ends on its result.
        AgentEvent::Compaction { stage, text } => {
            use std::io::Write as _;
            let text = po_term::width::sanitize_line(&text);
            match stage {
                po_agent::CompactionStage::Done => println!("\r\x1b[2K{}  · {text}{}", palette.dim, palette.reset),
                _ => {
                    print!("\r\x1b[2K{}  · {text}{}", palette.dim, palette.reset);
                    let _ = std::io::stdout().flush();
                }
            }
        }
        AgentEvent::PackSwitch { role, model, stage } => {
            let text = po_agent::pack::describe(role, &model, &stage);
            println!("{}  · {}{}", palette.dim, po_term::width::sanitize_line(&text), palette.reset);
        }
        AgentEvent::Replay => {}
        AgentEvent::ModelHeld { model, reason } => {
            let text = po_i18n::t!("agent.notice.model_held", model = model, reason = reason);
            println!("{}  ⏸ {}{}", palette.warn, po_term::width::sanitize_line(&text), palette.reset);
        }
        AgentEvent::ModelBack { model, minutes } => {
            let text = po_i18n::t!("agent.notice.model_back", model = model, minutes = minutes);
            println!("{}  ▶ {}{}", palette.accent, po_term::width::sanitize_line(&text), palette.reset);
        }
        AgentEvent::ContextWarning { message, .. } => {
            println!("{}  ⚠ {}{}", palette.accent, po_term::width::sanitize_line(&message), palette.reset);
        }
        AgentEvent::ContextWarningCleared | AgentEvent::Context { .. } | AgentEvent::Goals(_) => {}
        AgentEvent::LoopWarning { .. } | AgentEvent::LoopWarningCleared => {}
        AgentEvent::Asked { answer, .. } => {
            println!("{}  → {}{}", palette.accent, po_term::width::sanitize_line(&answer), palette.reset);
        }
        AgentEvent::TurnCompleted { usage, cost, local_share, local_seconds } => {
            // Local compute time only appears when there is some: on an entirely cloud session,
            // showing it at zero would be noise.
            let mut parts = vec![po_i18n::t!("chat.event.tokens", n = usage.total())];
            if cost > 0.0 {
                parts.push(format!("${cost:.4}"));
            }
            if local_seconds >= 0.05 {
                parts.push(po_i18n::t!("chat.event.local_compute", secs = format!("{local_seconds:.1}")));
                if local_share < 0.999 {
                    parts.push(po_i18n::t!("chat.event.local_share", pct = format!("{:.0}", local_share * 100.0)));
                }
            }
            state.line(palette.dim, palette.reset, "  ── ", &parts.join(" · "));
        }
    }
}

/// Links the TUI to the harness: it is through this bridge that keyboard shortcuts act on the
/// router and on the local servers.
struct PoHost {
    local: LocalManager,
    extras: Extras,
    /// What the session said when the turn started, for the commands typed during it.
    reports: Vec<(&'static str, commands::Reply)>,
    autosave: Autosave,
    labs: LabsFactory,
    /// No model answered when the session opened: the setup screen opens by itself.
    no_model: bool,
    /// What the journal of frictions has to say at startup, shown once as notes.
    friction_notes: Vec<String>,
    /// The local models found by the last look at the servers, taken at the next turn: one
    /// loaded since the session opened (on another card, by hand) joins the session's models.
    discovered: Arc<std::sync::Mutex<Option<Vec<ResolvedModel>>>>,
    /// The session's model was checked against its profile's start settings (once a session).
    profile_checked: bool,
    /// Keeps watch while a script holds the engine.
    guardian: crate::guardian::Guardian,
    /// The guardian's model, started on demand during a pause.
    brain: crate::guardian_brain::Brain,
}

/// What it takes to open the Po Labs session: the same models, approvals and questions as the
/// user's session, but its own conversation, in Po's source.
struct LabsFactory {
    resolved: Vec<ResolvedModel>,
    mode: BudgetMode,
    approver: Arc<dyn po_agent::Approver>,
    asker: Option<Arc<dyn po_agent::question::Asker>>,
    slots: Vec<(String, usize)>,
    parking: Option<String>,
}

impl LabsFactory {
    fn build(&self, main: &Agent) -> Option<Agent> {
        // Its own copy of Po's source, kept in git: the user's checkout is never touched.
        let source = crate::labs::workspace()?;
        let book = po_tui::labs::Notebook::load();
        let router = Router::new(self.resolved.iter().map(|m| m.spec.clone()).collect(), self.mode);
        let mut registry = Registry::with_builtins();
        registry.register(Arc::new(crate::labs::ApplyTool::for_workspace(source.clone())));
        let skills = po_tools::skills::discover(&source);
        if !skills.is_empty() {
            registry.register(Arc::new(po_tools::skills::SkillTool::new(skills)));
        }
        let mut system = system_prompt(&source, &serving_description(&self.resolved), false);
        system.push_str("\n\n");
        system.push_str(&crate::labs::implementation_guide(&source, &book.trial_text(), &book.current_text()));
        let ctx = ToolContext::new(Workspace::new(&source));
        // Its requests say who asks: working alongside, they show in the user's session.
        let approver: Arc<dyn Approver> = Arc::new(LabsApprover(self.approver.clone()));
        let mut agent = Agent::new(router, registry, ctx, system, approver);
        let handle = agent.pause_handle();
        agent.registry_mut().register(Arc::new(crate::labs::PauseTool { handle }));
        if let Some(asker) = &self.asker {
            agent.set_asker(Arc::new(LabsAsker(asker.clone())));
        }
        agent.settings = main.settings.clone();
        // Exploring, changing and building take more steps than a conversation turn.
        agent.max_steps = 150;
        // The work mode the user chose (plan, builder, bypass) applies to Po Labs too.
        // Po Labs follows the session's mode: in auto, it sets its goals too, and po_apply only
        // installs once Po has checked them.
        agent.work_mode().set(main.work_mode().get());
        for (endpoint, count) in &self.slots {
            agent.set_server_slots(endpoint.clone(), *count);
        }
        agent.set_profiles(po_agent::subagents::discover(&source, po_agent::subagents::global_dir().as_deref()));
        agent.subagent_settings = po_agent::subagents::SubagentSettings::load();
        agent.set_subagent_preamble(environment(&source));
        for model in &self.resolved {
            agent.attach(model.spec.id.clone(), build_provider(model));
        }
        // Its whole workspace is Po's source: changes there need no approval.
        agent.open_for_changes(&source);
        if let Some(endpoint) = &self.parking {
            crate::kv::attach(&mut agent, endpoint);
        }
        agent.title = Some("Po Labs".into());
        // The session left paused (or interrupted by a restart) is taken up where it was.
        let store = SessionStore::default_location();
        match book.session.as_ref().and_then(|id| store.load(id).ok()) {
            Some(saved) => {
                agent.session_key = Some(saved.id.clone());
                let paused = saved.paused.clone();
                agent.session = saved.into_session();
                agent.restore_turn(paused);
            }
            None => {
                let id = po_agent::store::generate_id();
                agent.session_key = Some(id.clone());
                // Kept with the request it works on: its history, to follow and read again.
                let _ = po_tui::labs::Notebook::modify(|book| book.attach_session(&id));
            }
        }
        Some(agent)
    }
}

/// The user's approver, for Po Labs: its requests are marked as its own.
struct LabsApprover(Arc<dyn Approver>);

#[async_trait]
impl Approver for LabsApprover {
    async fn approve(&self, tool: &str, input: &Value) -> bool {
        self.0.approve(&format!("Po Labs · {tool}"), input).await
    }
}

/// The user's asker, for Po Labs: its questions are marked as its own.
struct LabsAsker(Arc<dyn po_agent::question::Asker>);

#[async_trait]
impl po_agent::question::Asker for LabsAsker {
    async fn ask(&self, question: &po_agent::question::Question) -> Option<po_agent::question::Answer> {
        let mut marked = question.clone();
        marked.question = format!("Po Labs · {}", question.question);
        self.0.ask(&marked).await
    }
}

/// What is needed to save the session again at the end of every turn, under the same identifier.
struct Autosave {
    store: SessionStore,
    workspace: std::path::PathBuf,
    mode: BudgetMode,
    id: Option<String>,
}

impl PoHost {
    /// The session's model before a message: started if it is not serving (see `before_turn`).
    async fn prepare_model(&mut self, agent: &mut Agent) -> Option<po_tui::CommandOutput> {
        self.sync_loaded_models(agent);
        // A script stopped the local engine on purpose (`po hold`) and starts it again itself:
        // nothing here starts it behind its back - the turn waits for it (see the agent's call).
        if po_local::hold::active().is_some() {
            return None;
        }
        // The remembered default model is a discovered one: not with `discovery = false`.
        if crate::config::Config::load().0.discovery == Some(false) {
            return None;
        }
        // Once a session, the model it uses is checked against its profile's start settings: a
        // model started earlier with another profile (another session, a start without it) is
        // started again before it answers.
        if !self.profile_checked && agent.session_model().is_some_and(|m| agent.router().get(&m.id).is_some()) {
            self.profile_checked = true;
            let mut reply = commands::Reply::default();
            crate::engines_ui::ensure_profile_applied(agent, &mut self.local, true, &mut reply).await;
            if !reply.lines.is_empty() {
                return Some(output(reply));
            }
        }
        let prefs = po_local::prefs::LocalPrefs::load();
        let name = prefs.default_model?;
        if agent.router().get(&name).is_some() || agent.router().pinned().is_some_and(|p| agent.router().get(p).is_some()) {
            return None;
        }
        // If a background search and auto-start is under way, wait for it to complete - unless
        // the user asked to stop (Escape, the phone's cancel): then the message goes back to the
        // input rather than waiting out a load nobody wants.
        while crate::setup::is_running() {
            if po_tui::load_cancel_requested() {
                crate::setup::cancel();
                return Some(po_tui::CommandOutput { lines: Vec::new(), quit: true });
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        if crate::setup::register_if_ready(agent, &mut self.local).await {
            return None;
        }
        if po_tui::load_cancel_requested() {
            crate::setup::cancel();
            return Some(po_tui::CommandOutput { lines: Vec::new(), quit: true });
        }
        let mut reply = commands::Reply::default();
        let ready = crate::setup::start_default(agent, &mut self.local, true, &mut reply).await;
        if ready == crate::setup::Ready::No {
            crate::friction::note(po_agent::awareness::FrictionKind::ModelLoadFailed, "default_model", "the default model did not start", &name, agent.session_key.clone());
        }
        let mut out = output(reply);
        out.quit = ready != crate::setup::Ready::Yes;
        Some(out)
    }

    /// Adds the local models loaded since the session opened, found by the previous look, and
    /// looks again in the background: a turn never waits for the servers to answer. Not when
    /// the configuration turned discovery off (`discovery = false`: its models only).
    fn sync_loaded_models(&mut self, agent: &mut Agent) {
        // Where this session's local models are: the phone's list of loaded models asks there.
        let endpoints: Vec<String> = agent
            .router()
            .models()
            .iter()
            .filter_map(|spec| match &spec.origin {
                po_core::Origin::Local { endpoint, .. } => Some(endpoint.clone()),
                _ => None,
            })
            .collect();
        po_tui::control::mirror().set_endpoints(endpoints);
        if crate::config::Config::load().0.discovery == Some(false) {
            return;
        }
        let found = self.discovered.lock().ok().and_then(|mut slot| slot.take()).unwrap_or_default();
        for model in found {
            match agent.router().get(&model.spec.id).cloned() {
                None => {
                    agent.attach(model.spec.id.clone(), build_provider(&model));
                    agent.router_mut().add_model(model.spec);
                }
                // Known already (the remembered model, taken before the server was asked): what
                // the server says it reads is taken now - else an image was refused to a model
                // that reads them (Strata announces images, 2026-12-01).
                Some(known) if known.origin == model.spec.origin => {
                    let mut updated = known.clone();
                    let (now, served) = (&mut updated.capabilities, &model.spec.capabilities);
                    now.vision |= served.vision;
                    now.video |= served.video;
                    now.audio |= served.audio;
                    if updated.capabilities != known.capabilities {
                        agent.router_mut().add_model(updated);
                    }
                }
                Some(_) => {}
            }
        }
        let slot = self.discovered.clone();
        tokio::spawn(async move {
            let found = crate::config::discover_local().await;
            if let Ok(mut slot) = slot.lock() {
                *slot = Some(found);
            }
        });
    }
}

#[async_trait::async_trait(?Send)]
impl po_tui::Host for PoHost {
    fn completions(&self) -> Vec<(String, String)> {
        po_tui::complete::commands_from_help(commands::help_text())
    }

    fn command_names(&self) -> Vec<String> {
        po_tui::complete::commands_from_help(commands::help_text())
            .into_iter()
            .map(|(name, _)| name)
            .chain(commands::FRENCH_NAMES.iter().map(|name| (*name).to_owned()))
            .collect()
    }

    fn startup_warnings(&mut self) -> Vec<String> {
        crate::config::take_startup_warnings()
    }

    fn startup_notes(&mut self) -> Vec<String> {
        let mut notes: Vec<String> = crate::update::take_note().into_iter().collect();
        notes.append(&mut self.friction_notes);
        notes.extend(crate::rc::account_note());
        if !po_tools::trust::pending(&self.extras.workspace).is_empty() {
            notes.push(po_i18n::t!("cmd.permissions.waiting_note").to_owned());
        }
        notes
    }

    fn workspace(&self) -> Option<std::path::PathBuf> {
        Some(self.extras.workspace.clone())
    }

    fn after_turn(&mut self, agent: &Agent) {
        let a = &mut self.autosave;
        let mut id = a.id.clone();
        let _ = save_session(&a.store, agent, &a.workspace, a.mode, &mut id);
    }

    fn startup_prompt(&mut self) -> Option<String> {
        crate::labs::test_context().map(|_| po_i18n::t!("labs.test.start").to_owned())
    }

    fn labs_test(&mut self, trial: &po_tui::labs::Trial) -> Result<String, String> {
        crate::labs::open_test_window(trial)
    }

    fn labs_install_trial(&mut self, trial: &po_tui::labs::Trial) -> Result<(), String> {
        crate::labs::install_trial(trial)
    }

    fn guard(&mut self, held_secs: u64) -> Vec<String> {
        self.guardian.tick(held_secs)
    }

    async fn guardian_answer(&mut self, message: &str) -> Option<po_tui::GuardianReply> {
        if !crate::guardian_brain::Brain::available() {
            return None;
        }
        let server = self.local.supervisor.as_ref().map(|s| s.binary().to_path_buf())?;
        Some(match self.brain.answer(&server, message).await {
            Ok(reply) => po_tui::GuardianReply { answer: reply.answer, notices: reply.notices, forward: reply.forward },
            Err(err) => po_tui::GuardianReply { answer: po_i18n::t!("tui.guardian.failed", err = err).to_owned(), notices: Vec::new(), forward: vec![message.to_owned()] },
        })
    }

    fn guard_end(&mut self) {
        self.brain.stop();
    }

    fn engine_hold(&self) -> Option<(String, u64, bool)> {
        po_local::hold::active().map(|h| (h.reason.clone(), h.elapsed_secs(), h.take_back))
    }

    fn take_back(&mut self) -> String {
        if po_local::hold::request_take_back() {
            po_i18n::t!("chat.hold.take_back_asked").to_owned()
        } else {
            po_i18n::t!("chat.hold.take_back_none").to_owned()
        }
    }

    fn force_back(&mut self) -> String {
        // `po release`, on its own: it starts the model that ran and lifts the pause once it
        // answers, so the turn waiting for it goes on by itself. Detached, its output kept out
        // of the screen.
        let Ok(exe) = std::env::current_exe() else { return String::new() };
        let mut release = std::process::Command::new(exe);
        release.arg("release").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            release.creation_flags(0x0800_0000 | 0x0000_0200);
        }
        match release.spawn() {
            Ok(_) => po_i18n::t!("chat.hold.forced").to_owned(),
            Err(err) => err.to_string(),
        }
    }

    fn labs_agent(&mut self, main: &Agent) -> Option<Agent> {
        self.labs.build(main)
    }

    fn labs_undo(&mut self, trial: &po_tui::labs::Trial) -> po_tui::LabsWork<()> {
        let trial = trial.clone();
        Box::pin(async move { crate::labs::undo_trial(&trial).await })
    }

    fn labs_park(&mut self, trial: &po_tui::labs::Trial) -> po_tui::LabsWork<()> {
        let trial = trial.clone();
        Box::pin(async move { crate::labs::park_trial(&trial).await })
    }

    fn labs_unpark(&mut self, trial: &po_tui::labs::Trial) -> po_tui::LabsWork<(String, String, Option<String>)> {
        let trial = trial.clone();
        Box::pin(async move { crate::labs::unpark_trial(&trial).await })
    }

    fn labs_drop_parked(&mut self, trial: &po_tui::labs::Trial) {
        crate::labs::drop_parked(trial);
    }

    fn contribution_job(&mut self, kept: &po_tui::labs::Kept, remark: Option<&str>) -> Option<po_tui::labs::ContributionJob> {
        crate::labs::contribution_job(kept, remark)
    }

    fn contribution_share(&mut self, kept: &po_tui::labs::Kept, progress: po_tui::LabsProgress) -> po_tui::LabsWork<String> {
        Box::pin(crate::github::share(kept.clone(), progress))
    }

    fn share_target(&self) -> String {
        crate::github::Config::from_env().target()
    }

    fn contribution_edit(&mut self, kept: &po_tui::labs::Kept) -> po_tui::LabsWork<bool> {
        let kept = kept.clone();
        Box::pin(async move { crate::labs::edit_contribution(&kept).await })
    }

    fn contribution_edit_done(&mut self, trial: &po_tui::labs::Trial, keep: bool) -> po_tui::LabsWork<()> {
        let trial = trial.clone();
        Box::pin(async move { crate::labs::finish_contribution(&trial, keep).await })
    }

    fn settings(&mut self, agent: &Agent) -> Vec<po_tui::settings::Tab> {
        crate::settings_panel::tabs(agent, &self.extras, &crate::engines_ui::summary(&self.local))
    }

    async fn command(&mut self, line: &str, agent: &mut Agent) -> po_tui::CommandOutput {
        let reply = commands::execute(agent, &mut self.local, &mut self.extras, line).await;
        self.autosave.workspace = self.extras.workspace.clone();
        if let Some(key) = &agent.session_key {
            self.autosave.id = Some(key.clone());
        }
        output(reply)
    }

    async fn command_now(&mut self, line: &str, mode: Option<&po_agent::work_mode::WorkModeHandle>) -> Option<po_tui::CommandOutput> {
        if let Some(reply) = commands::now(line, mode).await {
            return Some(output(reply));
        }
        commands::during_turn(line, &self.extras, &self.reports).await.map(output)
    }

    fn startup_command(&mut self) -> Option<String> {
        // `discovery = false`: the configuration's models only - no engine looked for, none
        // started on its own (it started the remembered Strata, 2026-11-29).
        if crate::config::Config::load().0.discovery == Some(false) {
            return None;
        }
        // The engines are looked for at each start, in the background: `/moteurs` and the setup
        // screen then show them at once.
        crate::setup::start(None);
        let wanted = crate::setup::wanted_at_start(self.no_model);
        // Opened here by itself: the phones that follow the session open it too.
        crate::setup::offer(wanted);
        wanted.then(|| "/setup".to_owned())
    }

    async fn before_turn(&mut self, agent: &mut Agent) -> Option<po_tui::CommandOutput> {
        po_tui::clear_load_cancel();
        let mut said = commands::Reply::default();
        // A model the user started on the PC, the session's own gone: it answers, waited for if
        // it still loads - nothing else is started over it.
        if crate::config::Config::load().0.discovery != Some(false) {
            match crate::follow::before_message(agent, &mut self.local).await {
                Ok(None) => {}
                Ok(Some(text)) => said.accent(text),
                Err(crate::follow::Cancelled) => return Some(po_tui::CommandOutput { lines: Vec::new(), quit: true }),
            }
        }
        // Its model replaced on the engine by another session's: told, and started again below.
        if let Some(note) = crate::engine_share::forget_if_replaced(agent).await {
            said.warn(note);
        }
        if said.lines.is_empty() {
            return self.prepare_model(agent).await;
        }
        let mut out = output(said);
        if let Some(more) = self.prepare_model(agent).await {
            out.lines.extend(more.lines);
            out.quit = more.quit;
        }
        Some(out)
    }

    fn cycle_budget(&mut self, agent: &mut Agent) -> String {
        agent.router_mut().cycle_mode().label().to_owned()
    }

    fn local_listing(&mut self) -> Vec<String> {
        self.local.refresh();
        if self.local.catalog.is_empty() {
            return vec![po_i18n::t!("chat.host.no_gguf").to_owned()];
        }
        let mut lines = vec![self.local.status()];
        lines.extend(self.local.listing());
        lines
    }

    fn toggle_pin(&mut self, agent: &mut Agent) -> String {
        // The shortcut alternates between "let the router decide" and "pin the current local
        // model", the two frequent gestures during a session.
        match self.local.active_model_id.clone() {
            Some(id) if agent.router().get(&id).is_some() => {
                agent.router_mut().pin(Some(id.clone()));
                po_i18n::t!("chat.host.pinned", id = id)
            }
            _ => {
                agent.router_mut().pin(None);
                po_i18n::t!("chat.shortcut.auto_routing").to_owned()
            }
        }
    }

    fn local_models(&mut self) -> Vec<po_tui::state::LocalModel> {
        // The catalog is re-read on every opening: plans depend on free VRAM, which changes
        // during the session - a browser being closed, a game being quit.
        self.local.refresh();
        let active = self.local.active_model_id.clone();
        self.local
            .catalog
            .iter()
            .map(|entry| {
                let label = entry.label();
                po_tui::state::LocalModel {
                    detail: format!(
                        "{:>6} {} · {}",
                        entry.size_mib(),
                        po_i18n::t!("chat.unit_mib"),
                        if entry.plan.viable {
                            entry.plan.summary()
                        } else {
                            po_i18n::t!("chat.local.does_not_fit").to_owned()
                        }
                    ),
                    loaded: active.as_deref() == Some(label.as_str()),
                    viable: entry.plan.viable,
                    label,
                }
            })
            .collect()
    }

    fn server_state(&mut self) -> String {
        self.local.server_state()
    }

    async fn activate_local(&mut self, index: usize, agent: &mut Agent) -> String {
        // The picker counts from zero, `activate` from one: the conversion is done here rather
        // than in the interface, which does not need to know this convention.
        let message = match self.local.activate(index + 1, agent).await {
            Ok(msg) | Err(msg) => msg,
        };
        if let Some(id) = &self.local.active_model_id {
            let mut prefs = po_local::prefs::LocalPrefs::load();
            prefs.default_model = Some(id.clone());
            prefs.setup_seen = true;
            let _ = prefs.save();
        }
        message
    }

    async fn stop_local(&mut self, agent: &mut Agent) -> String {
        self.local.deactivate(agent).await
    }

    async fn command_menu(&mut self, line: &str, agent: &mut Agent) -> Option<po_tui::menu::Menu> {
        let _ = crate::setup::register_if_ready(agent, &mut self.local).await;
        crate::menus::menu(line, agent, &mut self.local, &self.extras).await
    }

    async fn turn_menus(&mut self, agent: &mut Agent) -> Vec<(String, po_tui::menu::Menu)> {
        let _ = crate::setup::register_if_ready(agent, &mut self.local).await;
        self.reports = commands::reports(agent, &mut self.local, &mut self.extras).await;
        crate::menus::turn_menus(agent, &mut self.local, &self.extras).await
    }

    async fn catalog_list(&mut self) -> Result<Vec<po_tui::catalog::Entry>, String> {
        commands::catalog_entries().await
    }

    async fn catalog_files(&mut self, name: &str) -> Result<Vec<(String, String)>, String> {
        commands::catalog_files(name).await
    }

    async fn catalog_act(&mut self, act: po_tui::catalog::Act, name: &str, agent: &mut Agent) -> Result<po_tui::catalog::Done, String> {
        commands::catalog_act(agent, &mut self.extras, act, name).await
    }

    fn follow_started(&mut self, agent: &mut Agent) -> Option<(String, bool)> {
        if crate::config::Config::load().0.discovery == Some(false) {
            return None;
        }
        crate::follow::poll(agent, &mut self.local)
    }

    async fn poll_ready(&mut self, agent: &mut Agent) -> Option<String> {
        if crate::setup::is_running() {
            return None;
        }
        if crate::setup::register_if_ready(agent, &mut self.local).await {
            let model_name = agent
                .router()
                .pinned()
                .or_else(|| agent.router().models().first().map(|m| m.id.as_str()))
                .unwrap_or_default()
                .to_owned();
            return Some(model_name);
        }
        None
    }

    fn cancel_model(&mut self) {
        crate::setup::cancel();
    }
}


/// A command's reply, as the interface shows it.
fn output(reply: commands::Reply) -> po_tui::CommandOutput {
    po_tui::CommandOutput {
        lines: reply
            .lines
            .into_iter()
            .map(|(tone, text)| {
                let (a, b) = commands::halves(&text);
                match tone {
                    Tone::Plain | Tone::Accent => po_tui::CardLine::Plain(text.trim_start().to_owned()),
                    Tone::Dim => po_tui::CardLine::Dim(text.trim_start().to_owned()),
                    Tone::Warn => po_tui::CardLine::Warn(text.clone()),
                    Tone::Section => po_tui::CardLine::Section(text.clone()),
                    Tone::Item => po_tui::CardLine::Item(a.to_owned(), b.to_owned()),
                    Tone::Field => po_tui::CardLine::Field(a.to_owned(), b.to_owned()),
                }
            })
            .collect(),
        quit: reply.quit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_prompt_says_who_po_is_without_anything_that_varies() {
        let first = system_prompt(std::path::Path::new("/work"), "", true);
        let second = system_prompt(std::path::Path::new("/work"), "", true);
        assert_eq!(first, second, "stable: the server's cache keeps it");
        assert!(first.contains("Po: you run inside Po") && first.contains(env!("CARGO_PKG_VERSION")));
        assert!(first.contains("[Po state]") && first.contains("never as a request from the user"));
        let unaware = system_prompt(std::path::Path::new("/work"), "", false);
        assert!(unaware.contains("Po: you run inside Po") && !unaware.contains("[Po state]"), "off: nothing about the state");
    }

    #[test]
    fn a_session_opens_empty_if_a_local_model_is_startable() {
        // Measured from an Android emulator over SSH: six GGUF files on disk, `llama-server`
        // installed, no server listening - and Po refused to open, advising to start a server by
        // hand. That is precisely what `/local` does.
        assert!(can_open_session(false, true, false));
    }

    #[test]
    fn with_nothing_to_start_the_session_refuses_to_open() {
        // Opening a session that no command can save would help nobody.
        assert!(!can_open_session(false, false, false));
    }

    #[test]
    fn a_single_prompt_requires_a_reachable_model() {
        // Nobody is there to type `/local`: better to say so right away.
        assert!(!can_open_session(false, true, true));
        assert!(can_open_session(true, false, true));
    }

    #[test]
    fn both_interfaces_share_the_same_keyboard() {
        // Po has two faces: the full-screen TUI in a rich terminal, the line mode everywhere
        // else - flaky SSH, Termux, pipe, `--yes`. Two different sets of shortcuts for the same
        // product is exactly the friction this project refuses.
        for (key, _) in po_tui::shortcuts() {
            // A letter alone: "Ctrl+Bksp" is a key's name, not Ctrl+B.
            let Some(letter) = key.strip_prefix("Ctrl+").filter(|k| !k.chars().nth(1).is_some_and(char::is_alphabetic)).and_then(|s| s.chars().next()) else {
                continue;
            };
            let letter = letter.to_ascii_lowercase();
            // Those of line editing, which both have (the arrows with Ctrl among them), are not
            // control; Ctrl+O (expand) and Ctrl+K (palette) only make sense on a laid-out screen.
            if !letter.is_ascii_alphabetic() || matches!(letter, 'c' | 'd' | 'u' | 'w' | 'z' | 'o' | 'k') {
                continue;
            }
            assert!(SHORTCUTS.contains(&letter), "Ctrl+{letter} exists in the TUI but not in line mode");
        }
    }

    #[test]
    fn shortcuts_do_not_steal_the_editing_keys() {
        // Commandeering Ctrl+A, Ctrl+E, Ctrl+U, Ctrl+K, Ctrl+W, Ctrl+C or Ctrl+D would break
        // forty-year-old reflexes. This test prevents a future shortcut from taking them.
        const RESERVED: [char; 7] = ['a', 'c', 'd', 'e', 'k', 'u', 'w'];
        for letter in SHORTCUTS {
            assert!(!RESERVED.contains(&letter), "Ctrl+{letter} belongs to line editing");
        }
    }

    #[test]
    fn every_shortcut_is_documented_in_the_help() {
        // A shortcut nobody knows about does not exist.
        po_i18n::set_lang(po_i18n::Lang::Fr);
        let help = shortcuts_help();
        for letter in SHORTCUTS {
            let expected = format!("Ctrl+{}", letter.to_ascii_uppercase());
            assert!(help.contains(&expected), "{expected} missing from /aide");
        }
    }

    #[test]
    fn shortcuts_are_distinct() {
        let mut seen = SHORTCUTS.to_vec();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), SHORTCUTS.len(), "two shortcuts for the same key");
    }

    #[test]
    fn budget_modes_parse_in_french_and_english() {
        assert_eq!(parse_budget("balanced"), Some(BudgetMode::Balanced));
        assert_eq!(parse_budget("equilibre"), Some(BudgetMode::Balanced));
        assert_eq!(parse_budget("save-max-tokens"), Some(BudgetMode::SaveMaxTokens));
        assert_eq!(parse_budget("economie"), Some(BudgetMode::SaveMaxTokens));
        assert_eq!(parse_budget("OFFLINE"), Some(BudgetMode::Offline));
        assert_eq!(parse_budget("  balanced  "), Some(BudgetMode::Balanced));
        assert_eq!(parse_budget("whatever"), None);
    }

    #[test]
    fn without_color_the_palette_is_empty() {
        // A colorless terminal must receive no sequence: this is what makes the output usable
        // in a pipe or a log file.
        let palette = Palette { dim: "", accent: "", warn: "", error: "", reset: "" };
        assert!(palette.accent.is_empty() && palette.reset.is_empty());
    }
}
