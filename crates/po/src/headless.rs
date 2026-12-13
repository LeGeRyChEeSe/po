//! A session without a terminal: what Po's service opens when the phone asks for a new session
//! (or to resume a saved one while no Po has it open).
//!
//! It is the same session as in a terminal - same agent, same commands, same approvals - driven
//! through the local control server instead of the keyboard. Everything it does goes to the
//! [`po_tui::control::Mirror`], which the service forwards to the phone; the phone's message,
//! command, approval or answer comes back as a control request.
//!
//! During a turn it behaves as the terminal does: a setting is applied at the turn's next safe
//! point (after the tools of the step in progress, before the model is called again), a message
//! reaches the model there too, a command's menu opens from those prepared at the turn's start,
//! and the turn can be paused and resumed.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use po_agent::Agent;
use po_tui::control::{self, Action};
use po_tui::menu::Menu;
use po_tui::question::QuestionRequest;
use po_tui::{ApprovalRequest, Host};
use tokio::sync::mpsc;

/// A session nobody has followed or used for this long ends by itself: it would otherwise hold
/// its model and memory for nothing.
const IDLE_LIMIT: Duration = Duration::from_secs(6 * 3600);

/// What the queue holds for "go on with the paused turn" (▶): not a message, never shown.
const GO_ON: &str = "\u{1}go on";

/// What waits: messages and commands for later, the settings for the next safe point, and
/// whether the user paused the turn.
#[derive(Default)]
struct Waiting {
    queue: VecDeque<String>,
    deferred: Vec<String>,
    paused: bool,
    /// The message could not go (its model not loaded, the user's choice): what waits stays
    /// until the user does something, rather than being tried again at once.
    held: bool,
}

/// Whether the session's local model is in memory, as its server last said.
static MODEL_LOADED: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);

/// Asks it in the background; the next beat shows it.
fn look_at_model(agent: &Agent) {
    let Some(po_core::Origin::Local { endpoint, .. }) = agent.session_model().map(|m| m.origin) else {
        *MODEL_LOADED.lock().unwrap_or_else(|e| e.into_inner()) = None;
        return;
    };
    tokio::spawn(async move {
        let loaded = po_tui::local_model_loaded(&endpoint).await;
        *MODEL_LOADED.lock().unwrap_or_else(|e| e.into_inner()) = Some(loaded);
    });
}

/// What the phone's status shows, read from the agent itself.
fn publish(agent: &Agent, waiting: &Waiting, busy: bool) {
    control::mirror().status(status(agent, waiting, busy));
}

fn status(agent: &Agent, waiting: &Waiting, busy: bool) -> po_wire::Status {
    let model = agent.session_model();
    let prefs = po_local::prefs::LocalPrefs::load();
    let current_loading = po_tui::control::mirror().shown_loading();
    let model_name = model.as_ref().map(|m| m.id.clone())
        .or_else(|| agent.router().pinned().map(str::to_owned))
        .or_else(|| current_loading.as_ref().map(|l| l.model.clone()))
        .or_else(|| prefs.default_model.clone())
        .unwrap_or_default();
    let placement = if !model_name.is_empty() {
        // Only the cards' names and indices are shown: a recent detection does.
        let hardware = po_local::Hardware::cards();
        if let Some(place) = prefs.model(&model_name).placement.as_ref() {
            Some(place.describe(&hardware))
        } else if !hardware.gpus.is_empty() {
            let gpu_names: Vec<String> = hardware.gpus.iter()
                .filter_map(|g| g.index.map(|i| format!("GPU {i} ({})", po_local::placement::short_name(&g.name))))
                .collect();
            if gpu_names.is_empty() {
                Some("GPU".into())
            } else {
                Some(gpu_names.join(", "))
            }
        } else {
            Some("CPU".into())
        }
    } else {
        None
    };
    let bd = agent.context_breakdown();
    po_wire::Status {
        title: agent.title.clone(),
        model: model_name,
        model_label: String::new(),
        pinned: agent.router().pinned().map(str::to_owned),
        pack: agent.pack().map(|p| p.id.clone()),
        replay: None,
        models: agent.router().models().iter().map(|m| m.id.clone()).collect(),
        model_labels: Vec::new(),
        model_engines: po_tui::model_engines(agent),
        work_mode: agent.work_mode().get().label().to_owned(),
        budget: agent.router().mode().label().to_owned(),
        effort: agent.settings.reasoning_effort.clone(),
        busy,
        context_used: agent.estimated_request_tokens(),
        context_window: model.map(|m| m.context_window).unwrap_or(0),
        cost: agent.session.ledger.total_cost(),
        queued: waiting.queue.iter().filter(|q| *q != GO_ON).count(),
        queue: waiting.queue.iter().filter(|q| *q != GO_ON).cloned().collect(),
        paused: waiting.paused || (!busy && agent.is_paused()),
        labs: LABS_HOST.load(Ordering::Relaxed),
        engine: po_tui::engine_of(agent),
        generation_tok_s: 0.0,
        prefill_tok_s: 0.0,
        // The mirror puts it in.
        offer: None,
        loading: current_loading,
        workspace: agent.workspace_root().display().to_string(),
        placement,
        branch: po_tui::statusline::git().and_then(|g| g.branch),
        git_added: po_tui::statusline::git().map(|g| g.added).unwrap_or(0),
        git_removed: po_tui::statusline::git().map(|g| g.removed).unwrap_or(0),
        context_tools: bd.tools,
        context_thinking: bd.thinking,
        context_assistant: bd.assistant,
        context_user: bd.user,
        context_system: bd.system,
        context_warning: None,
        loop_warning: None,
        instant_tok_s: 0.0,
        last_prefill_tok_s: 0.0,
        model_vram_mib: None,
        model_ram_mib: None,
        model_gpu_name: None,
        secondary_model: None,
        dynamic_action: None,
        // What runs at once, the server's slots bounding the user's setting.
        subagent_parallel: agent.session_model().map(|m| agent.parallel_limit(&m) as u32).unwrap_or(1),
        subagent_model: None,
        working_models: Vec::new(),
        secondary_candidates: Vec::new(),
        model_loaded: *MODEL_LOADED.lock().unwrap_or_else(|e| e.into_inner()),
        goals: Vec::new(),
        labs_state: LABS_HOST.load(Ordering::Relaxed).then(|| host_labs_state(busy)),
        jobs: po_tui::jobs_state(),
        hold: None,
    }
}

fn commands_json(commands: &[(String, String)]) -> String {
    let list: Vec<po_wire::CommandInfo> = commands.iter().map(|(n, d)| po_wire::CommandInfo { name: n.clone(), description: d.clone() }).collect();
    serde_json::to_string(&list).unwrap_or_else(|_| "[]".into())
}

fn menu_json(menu: Option<&Menu>) -> String {
    serde_json::to_string(&menu.map(control::wire_menu)).unwrap_or_else(|_| "null".into())
}

/// The menu prepared at the turn's start for `line`.
fn turn_menu<'a>(menus: &'a [(String, Menu)], line: &str) -> Option<&'a Menu> {
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    menus.iter().find(|(l, _)| *l == line).map(|(_, m)| m)
}

/// An answer to the approval or question waiting, if it is the one meant; or a change to the
/// messages waiting.
fn answer(input: &po_wire::Input, approval: &mut Option<ApprovalRequest>, question: &mut Option<QuestionRequest>, waiting: &mut Waiting) -> (String, bool) {
    match input {
        po_wire::Input::Approve { id, granted } => match approval.take() {
            Some(request) if *id == 0 || request.id == *id => {
                request.answer(*granted);
                (po_i18n::t!("common.done").to_owned(), false)
            }
            other => {
                *approval = other;
                (po_i18n::t!("tui.control.nothing_pending").to_owned(), true)
            }
        },
        po_wire::Input::Answer { id, choice, text } => match question.take() {
            Some(request) if *id == 0 || request.id == *id => {
                let options = request.question.options.len();
                let answer = match (choice, text) {
                    (Some(i), _) if (*i as usize) < options => po_agent::question::Answer::Choice(*i as usize),
                    (_, Some(t)) if !t.trim().is_empty() => po_agent::question::Answer::Text(t.trim().to_owned()),
                    _ => po_agent::question::Answer::Declined,
                };
                request.answer(answer);
                (po_i18n::t!("common.done").to_owned(), false)
            }
            other => {
                *question = other;
                (po_i18n::t!("tui.control.nothing_pending").to_owned(), true)
            }
        },
        po_wire::Input::Unqueue { index } => match waiting.queue.remove(*index as usize) {
            Some(text) => (po_i18n::t!("tui.toast.queued_cancelled", text = text), false),
            None => (po_i18n::t!("tui.control.queue_gone").to_owned(), true),
        },
        po_wire::Input::Requeue { index, text } if !text.trim().is_empty() => match waiting.queue.get_mut(*index as usize) {
            Some(slot) => {
                *slot = text.trim().to_owned();
                (po_i18n::t!("tui.control.queue_edited").to_owned(), false)
            }
            None => (po_i18n::t!("tui.control.queue_gone").to_owned(), true),
        },
        _ => (po_i18n::t!("tui.control.nothing_running").to_owned(), false),
    }
}

/// Runs a command between turns: its report goes to the phone; true if it asks to quit.
async fn command(agent: &mut Agent, host: &mut impl Host, line: &str) -> (bool, (String, bool)) {
    let mirror = control::mirror();
    let output = host.command(line, agent).await;
    // The history first, its report after: a command that replaces the conversation (`/compact`,
    // `/new`, `/reprendre`) sends a reset, and a report sent before it would be wiped out with
    // the rest - the phone would show the conversation shrink, with no word about why.
    mirror.sync(agent.session_key.as_deref(), &agent.session.messages, &agent.session.archive);
    mirror.push(po_wire::Event::CommandOutput { command: line.to_owned(), lines: control::wire_lines(&output.lines) });
    let text: Vec<String> = output.lines.iter().map(po_tui::CardLine::text).collect();
    let reply = (if text.is_empty() { po_i18n::t!("common.done").to_owned() } else { text.join("\n") }, output.lines.iter().any(po_tui::CardLine::is_warn));
    (output.quit, reply)
}

/// Runs the session until the phone closes it, `/quit`, or a long idle.
pub async fn run(
    agent: &mut Agent,
    host: &mut impl Host,
    mut approvals: mpsc::UnboundedReceiver<ApprovalRequest>,
    mut questions: mpsc::UnboundedReceiver<QuestionRequest>,
) -> Result<(), String> {
    let (tx, mut requests) = mpsc::unbounded_channel::<control::Request>();
    let _server = control::start_as(host.workspace(), tx, "headless").await.map_err(|e| e.to_string())?;
    // The subagents are followed from the phone as in the terminal's frame.
    let (monitor_tx, mut monitor) = mpsc::unbounded_channel();
    agent.set_subagent_monitor(monitor_tx);
    let mirror = control::mirror();
    mirror.sync(agent.session_key.as_deref(), &agent.session.messages, &agent.session.archive);
    let mut waiting = Waiting::default();
    // The engines are looked for in the background: the default model can start at the first
    // message. The first time, or with no model at all, the phone opens the setup screen.
    crate::setup::set_start_role(agent.role());
    crate::setup::start(None);
    // What the engines do for any Po of the PC shows here too (a pack's model loading).
    crate::engines_ops::watch_activity();
    crate::setup::offer(crate::setup::wanted_at_start(agent.router().models().is_empty()));
    publish(agent, &waiting, false);
    let commands = host.completions();
    let mut last_activity = Instant::now();
    let mut closing = false;
    // The jobs as last seen (id, running): one of this Po's that ends wakes it, as in the
    // terminal - a generation used to end with no one told, and Po waited for the user.
    let mut jobs_known: Option<Vec<(String, bool)>> = None;
    while !closing {
        if let Some(wakes) = jobs_ended(&mut jobs_known) {
            for (heads, wake) in wakes {
                mirror.push(po_wire::Event::Heads { title: agent.title.clone().unwrap_or_else(|| "Po".into()), text: heads, log: true });
                if let Some(wake) = wake {
                    waiting.queue.push_back(wake);
                }
            }
            last_activity = Instant::now();
            publish(agent, &waiting, false);
        }
        // A paused turn keeps what waits: it goes in when the turn goes on.
        if !(agent.is_paused() && waiting.paused)
            && !waiting.held
            && let Some(next) = waiting.queue.pop_front()
        {
            last_activity = Instant::now();
            if next.starts_with('/') {
                let (quit, _) = command(agent, host, &next).await;
                if po_tui::take_go_on_after() {
                    waiting.paused = false;
                    waiting.queue.push_front(GO_ON.to_owned());
                }
                publish(agent, &waiting, false);
                if quit {
                    break;
                }
            } else {
                // Taken back by the user while its model loads: not sent.
                let mut next = Some(next);
                // Its model first: started if it is not serving (the message waits meanwhile).
                // The phone is told before it starts, not after: a model takes tens of seconds,
                // and `follow` keeps saying what it is doing while it loads. A paused turn too:
                // reopened after the PC restarted, its model no longer runs.
                {
                    // The message itself is shown waiting: it was seen nowhere until the model answered.
                    let pending = |next: &Option<String>, waiting: &Waiting| -> Vec<String> {
                        next.iter().chain(&waiting.queue).filter(|q| *q != GO_ON).cloned().collect()
                    };
                    // The keyboard of the phone stays live while the model loads: Interrupt (or a
                    // cancel command) stops the load, a message sent meanwhile goes to the queue.
                    // The status published meanwhile is a snapshot: `before_turn` holds the agent.
                    let mut base = status(agent, &waiting, true);
                    base.queue = pending(&next, &waiting);
                    base.queued = base.queue.len();
                    control::mirror().status(base.clone());
                    // A question asked meanwhile (load a model that spills into the PC's memory?).
                    let mut asked: Option<QuestionRequest> = None;
                    let prepared = {
                        let work = host.before_turn(agent);
                        tokio::pin!(work);
                        loop {
                            tokio::select! {
                                output = &mut work => break output,
                                Some(request) = questions.recv(), if asked.is_none() => asked = Some(request),
                                Some(request) = requests.recv() => {
                                    last_activity = Instant::now();
                                    let reply = match request.action {
                                        Action::Input(input @ po_wire::Input::Answer { .. }) => answer(&input, &mut None, &mut asked, &mut waiting),
                                        Action::Input(po_wire::Input::Interrupt) => {
                                            po_tui::request_load_cancel();
                                            (po_i18n::t!("setup.load_cancelled").to_owned(), false)
                                        }
                                        Action::Command(ref line) if po_tui::cancel_load_wanted(line) => {
                                            po_tui::request_load_cancel();
                                            (po_i18n::t!("setup.load_cancelled").to_owned(), false)
                                        }
                                        Action::Command(line) => {
                                            waiting.queue.push_back(line);
                                            (po_i18n::t!("tui.control.queued_command").to_owned(), false)
                                        }
                                        Action::Prompt(text) => {
                                            waiting.queue.push_back(text);
                                            (po_i18n::t!("tui.control.queued_prompt").to_owned(), false)
                                        }
                                        // The places the phone sees count the message whose model loads first.
                                        Action::Input(po_wire::Input::Unqueue { index: 0 }) if next.as_deref().is_some_and(|n| n != GO_ON) => {
                                            po_tui::request_load_cancel();
                                            let text = next.take().unwrap_or_default();
                                            (po_i18n::t!("tui.toast.queued_cancelled", text = text), false)
                                        }
                                        Action::Input(po_wire::Input::Requeue { index: 0, ref text }) if next.as_deref().is_some_and(|n| n != GO_ON) && !text.trim().is_empty() => {
                                            next = Some(text.trim().to_owned());
                                            (po_i18n::t!("tui.control.queue_edited").to_owned(), false)
                                        }
                                        Action::Input(input @ (po_wire::Input::Unqueue { .. } | po_wire::Input::Requeue { .. })) => {
                                            let first = u32::from(next.as_deref().is_some_and(|n| n != GO_ON));
                                            let input = match input {
                                                po_wire::Input::Unqueue { index } => po_wire::Input::Unqueue { index: index - first },
                                                po_wire::Input::Requeue { index, text } => po_wire::Input::Requeue { index: index - first, text },
                                                other => other,
                                            };
                                            answer(&input, &mut None, &mut None, &mut waiting)
                                        }
                                        Action::Close => {
                                            po_tui::request_load_cancel();
                                            let _ = po_tui::control::close_as_quit();
                                            closing = true;
                                            (po_i18n::t!("tui.control.closing").to_owned(), false)
                                        }
                                        other => control_read_headless(&commands, &other),
                                    };
                                    let _ = request.reply.send(reply);
                                    let mut shown = base.clone();
                                    shown.queue = pending(&next, &waiting);
                                    shown.queued = shown.queue.len();
                                    control::mirror().status(shown);
                                }
                            }
                        }
                    };
                    if let Some(output) = prepared {
                        mirror.push(po_wire::Event::CommandOutput { command: po_i18n::t!("tui.model.preparing_title").to_owned(), lines: control::wire_lines(&output.lines) });
                        if output.quit {
                            // Cancelled (or no model to answer with): the message is put back,
                            // and waits for the user (a model chosen, loaded, the message sent
                            // again) - tried again at once, it asked the same question forever.
                            // Taken back meanwhile, there is nothing to put back.
                            waiting.held = next.is_some();
                            waiting.queue.extend(next.take());
                            waiting.queue.rotate_right(usize::from(waiting.held));
                            publish(agent, &waiting, false);
                            continue;
                        }
                    }
                    publish(agent, &waiting, false);
                }
                let Some(next) = next.filter(|_| !closing) else { continue };
                let prompt = (next != GO_ON).then_some(next.as_str());
                closing = turn(agent, host, prompt, &mut requests, &mut approvals, &mut questions, &mut monitor, &mut waiting, &commands).await;
            }
            continue;
        }
        tokio::select! {
            request = requests.recv() => {
                let Some(request) = request else { break };
                last_activity = Instant::now();
                waiting.held = false;
                let reply = match request.action {
                    Action::Prompt(text) => {
                        // A paused turn takes the message where it stopped, and goes on.
                        waiting.paused = false;
                        waiting.queue.push_back(text);
                        (po_i18n::t!("tui.control.prompt_sent").to_owned(), false)
                    }
                    // A command runs at once, and its report is the answer.
                    Action::Command(line) => {
                        let (quit, reply) = command(agent, host, &line).await;
                        closing = quit;
                        if let Some(text) = po_tui::take_send_after() {
                            waiting.queue.push_back(text);
                        }
                        if po_tui::take_go_on_after() {
                            waiting.paused = false;
                            waiting.queue.push_front(GO_ON.to_owned());
                        }
                        reply
                    }
                    Action::Input(po_wire::Input::Resume) if agent.is_paused() => {
                        // Through the queue, ahead of what waits: its model is started (and the
                        // phone told so) as for a message, rather than the turn waiting silently.
                        waiting.paused = false;
                        waiting.queue.push_front(GO_ON.to_owned());
                        (po_i18n::t!("tui.labs.resumed").to_owned(), false)
                    }
                    Action::Input(input) => answer(&input, &mut None, &mut None, &mut waiting),
                    Action::Menu(line) => {
                        let menu = host.command_menu(&line, agent).await;
                        (menu_json(menu.as_ref()), false)
                    }
                    Action::Commands => (commands_json(&commands), false),
                    Action::Close => {
                        // The phone chose already whether the model goes (it unloads it first).
                        let _ = po_tui::control::close_as_quit();
                        closing = true;
                        (po_i18n::t!("tui.control.closing").to_owned(), false)
                    }
                    Action::Restart => (po_i18n::t!("headless.no_restart").to_owned(), true),
                    Action::Status | Action::Screen | Action::Transcript { .. } => (control::mirror().info().to_string(), false),
                };
                let _ = request.reply.send(reply);
                publish(agent, &waiting, false);
            }
            Some(update) = monitor.recv() => mirror.subagent(&update),
            // Often enough to see a job end; the session closes when idle long, never while
            // one of its jobs runs.
            _ = tokio::time::sleep(Duration::from_secs(2)) => {
                // A model the user started on the PC: said as it comes, then this session's.
                if let Some((text, changed)) = host.follow_started(agent) {
                    mirror.push(po_wire::Event::Notice { text });
                    waiting.held &= !changed;
                }
                look_at_model(agent);
                publish(agent, &waiting, false);
                if jobs_known.as_ref().is_some_and(|known| known.iter().any(|(_, running)| *running)) {
                    last_activity = Instant::now();
                }
                if last_activity.elapsed() >= IDLE_LIMIT {
                    break;
                }
            }
        }
    }
    if control::handed_over() {
        mirror.push(po_wire::Event::Notice { text: po_i18n::t!("headless.handed_over").to_owned() });
    } else {
        mirror.push(po_wire::Event::Closed);
    }
    // Followers get the end before the server goes.
    tokio::time::sleep(Duration::from_millis(300)).await;
    Ok(())
}

/// The jobs that ended since last seen: what tells it, and what wakes Po (its own jobs). `None`
/// when nothing changed.
fn jobs_ended(known: &mut Option<Vec<(String, bool)>>) -> Option<Vec<(String, Option<String>)>> {
    let jobs = po_tools::jobs::mine();
    let now: Vec<(String, bool)> = jobs.iter().map(|(job, state)| (job.id.clone(), state.running())).collect();
    let before = known.replace(now.clone())?;
    let mut ended = Vec::new();
    for (job, state) in &jobs {
        if !state.running() && before.iter().any(|(id, running)| *id == job.id && *running) {
            ended.push((po_tui::job_ended_heads(job, *state), po_tui::job_wake(job, *state)));
        }
    }
    let changed = !ended.is_empty() || before.iter().filter(|(_, r)| *r).count() != now.iter().filter(|(_, r)| *r).count();
    changed.then_some(ended)
}

/// What the phone asked for, answered between turns while a model loads.
fn control_read_headless(commands: &[(String, String)], action: &Action) -> (String, bool) {
    match action {
        // The menus prepared at the turn's start are not available while a model loads.
        Action::Menu(_) => (menu_json(None), false),
        Action::Commands => (commands_json(commands), false),
        Action::Close => (po_i18n::t!("tui.control.closing").to_owned(), true),
        Action::Restart => (po_i18n::t!("headless.no_restart").to_owned(), true),
        Action::Status | Action::Screen | Action::Transcript { .. } => (control::mirror().info().to_string(), false),
        _ => (po_i18n::t!("tui.control.terminal_session").to_owned(), false),
    }
}

/// One turn (`prompt` None: a paused turn goes on), kept answerable from the phone: approvals,
/// questions, settings, messages, a pause, a stop. True if the phone asked to close the session
/// meanwhile.
#[allow(clippy::too_many_arguments)]
async fn turn(
    agent: &mut Agent,
    host: &mut impl Host,
    prompt: Option<&str>,
    requests: &mut mpsc::UnboundedReceiver<control::Request>,
    approvals: &mut mpsc::UnboundedReceiver<ApprovalRequest>,
    questions: &mut mpsc::UnboundedReceiver<QuestionRequest>,
    monitor: &mut mpsc::UnboundedReceiver<po_agent::SubagentUpdate>,
    waiting: &mut Waiting,
    commands: &[(String, String)],
) -> bool {
    let mirror = control::mirror();
    let started = Instant::now();
    let checkpoint = agent.session.messages.len();
    // What the turn changes in files is kept as it was, to undo it (`/rewind`), as in the terminal.
    if prompt.is_some() && !agent.is_paused() {
        po_tools::checkpoint::begin_turn(checkpoint);
    }
    let first_exchange = agent.title.is_none();
    publish(agent, waiting, true);
    let pause: Arc<AtomicBool> = agent.pause_handle();
    let mode = agent.work_mode();
    let mut approval: Option<ApprovalRequest> = None;
    let mut question: Option<QuestionRequest> = None;
    let mut interrupted = false;
    let mut closing = false;
    let mut finished = None;
    // A paused session (saved mid-turn, or paused by the user) takes the message where it stopped.
    let mut first = match prompt {
        Some(text) if agent.is_paused() => {
            agent.inject_user_message(text);
            mirror.push(po_wire::Event::User { text: text.to_owned() });
            mirror.turn_started(None);
            None
        }
        Some(text) => {
            mirror.turn_started(Some(text));
            Some(text.to_owned())
        }
        None => {
            mirror.turn_started(None);
            None
        }
    };
    // During the turn the agent is busy: the menus open on these. Prepared once the message is
    // shown and the turn is said started, not before: the phone saw nothing for seconds.
    let menus = host.turn_menus(agent).await;
    loop {
        let (tx, mut events) = mpsc::unbounded_channel();
        let mut sink = move |event| {
            let _ = tx.send(event);
        };
        // The agent is busy with the turn: what changes meanwhile (the messages waiting, the
        // pause) is set on this.
        let mut shown = status(agent, waiting, true);
        {
            let prompt = first.take();
            let work = async {
                match &prompt {
                    Some(text) => agent.turn(text, &mut sink).await,
                    None => agent.resume(&mut sink).await,
                }
            };
            tokio::pin!(work);
            while finished.is_none() && !interrupted {
                tokio::select! {
                    result = &mut work => finished = Some(result),
                    Some(event) = events.recv() => mirror.agent(&event),
                    Some(update) = monitor.recv() => mirror.subagent(&update),
                    Some(request) = approvals.recv(), if approval.is_none() => approval = Some(request),
                    Some(request) = questions.recv(), if question.is_none() => question = Some(request),
                    Some(request) = requests.recv() => {
                        let reply = match request.action {
                            Action::Input(po_wire::Input::Interrupt) => {
                                interrupted = true;
                                (po_i18n::t!("tui.control.interrupted").to_owned(), false)
                            }
                            Action::Input(po_wire::Input::Pause) => {
                                pause.store(true, Ordering::Relaxed);
                                waiting.paused = true;
                                (po_i18n::t!("tui.labs.pausing").to_owned(), false)
                            }
                            Action::Input(po_wire::Input::Resume) => {
                                waiting.paused = false;
                                (po_i18n::t!("tui.labs.resumed").to_owned(), false)
                            }
                            Action::Input(input) => answer(&input, &mut approval, &mut question, waiting),
                            // As if typed: it reaches the model at the next safe point.
                            // Written while a question waits: the turn is held by it, so the
                            // message goes to it, for the model to judge.
                            Action::Prompt(text) if !text.starts_with(['!', '/']) && question.is_some() => {
                                if let Some(request) = question.take() {
                                    request.answer(po_agent::question::Answer::Aside(text.trim().to_owned()));
                                }
                                (po_i18n::t!("tui.control.prompt_sent").to_owned(), false)
                            }
                            Action::Prompt(text) => {
                                if !text.starts_with('!') {
                                    pause.store(true, Ordering::Relaxed);
                                }
                                waiting.queue.push_back(text);
                                (po_i18n::t!("tui.control.queued_prompt").to_owned(), false)
                            }
                            // A session to replace, Po to leave: once the turn is over.
                            Action::Command(line) if po_tui::stops_the_turn(&line) => {
                                waiting.queue.push_back(line);
                                (po_i18n::t!("tui.control.queued_command").to_owned(), false)
                            }
                            // Needing neither the agent nor the turn's end: at once. Otherwise a
                            // setting: applied at the next safe point, the last value of one setting
                            // winning over an earlier one.
                            Action::Command(line) => {
                                if let Some(output) = host.command_now(&line, Some(&mode)).await {
                                    mirror.push(po_wire::Event::CommandOutput { command: line.clone(), lines: control::wire_lines(&output.lines) });
                                    let text: Vec<String> = output.lines.iter().map(po_tui::CardLine::text).collect();
                                    shown.work_mode = mode.get().label().to_owned();
                                    (if text.is_empty() { po_i18n::t!("common.done").to_owned() } else { text.join("\n") }, false)
                                } else {
                                    let words: Vec<&str> = line.split_whitespace().collect();
                                    if let [name, _] = words[..] {
                                        waiting.deferred.retain(|c| {
                                            let earlier: Vec<&str> = c.split_whitespace().collect();
                                            !(earlier.len() == 2 && earlier[0] == name)
                                        });
                                    }
                                    waiting.deferred.push(line);
                                    pause.store(true, Ordering::Relaxed);
                                    (po_i18n::t!("tui.control.noted").to_owned(), false)
                                }
                            }
                            Action::Menu(line) => match control::live_turn_menu(&line) {
                                Some(menu) => (menu_json(Some(&menu)), false),
                                None => (menu_json(turn_menu(&menus, &line)), false),
                            },
                            Action::Commands => (commands_json(commands), false),
                            Action::Close => {
                                interrupted = true;
                                closing = true;
                                (po_i18n::t!("tui.control.closing").to_owned(), false)
                            }
                            Action::Restart => (po_i18n::t!("headless.no_restart").to_owned(), true),
                            Action::Status | Action::Screen | Action::Transcript { .. } => (control::mirror().info().to_string(), false),
                        };
                        let _ = request.reply.send(reply);
                        shown.queued = waiting.queue.len();
                        shown.queue = waiting.queue.iter().cloned().collect();
                        shown.paused = waiting.paused;
                        mirror.status(shown.clone());
                    }
                }
            }
        }
        while let Ok(event) = events.try_recv() {
            mirror.agent(&event);
        }
        while let Ok(update) = monitor.try_recv() {
            mirror.subagent(&update);
        }
        if interrupted || !agent.is_paused() {
            break;
        }
        // Paused by the user: the agent keeps its turn, to go on later.
        if waiting.paused {
            break;
        }
        // Safe point: the tools have returned their results, the model has not resumed yet.
        for line in std::mem::take(&mut waiting.deferred) {
            let _ = command(agent, host, &line).await;
        }
        let mut rest = VecDeque::new();
        while let Some(text) = waiting.queue.pop_front() {
            if text.starts_with('/') || text.starts_with('!') {
                rest.push_back(text);
                continue;
            }
            agent.inject_user_message(&text);
            mirror.push(po_wire::Event::User { text });
        }
        waiting.queue = rest;
        finished = None;
        publish(agent, waiting, true);
    }
    pause.store(false, Ordering::Relaxed);
    // Unanswered, they are refused (and the phone is told) when dropped.
    drop(approval);
    drop(question);
    agent.end_turn_slot();
    if interrupted {
        agent.cancel_background();
        match agent.keep_after_interruption(checkpoint) {
            // Paused rather than lost: ▶ or a message takes it up again.
            po_agent::Interrupted::Resumable => {
                waiting.paused = true;
                mirror.push(po_wire::Event::Notice { text: po_i18n::t!("tui.note.interrupted_kept").to_owned() });
            }
            po_agent::Interrupted::Complete => waiting.paused = false,
            po_agent::Interrupted::Nothing => {
                waiting.paused = false;
                po_tui::restore_after_interruption(&mut agent.session.messages, checkpoint);
            }
        }
    }
    // The jobs the turn kept for its end (`bash` with `after_turn`): now, or none if it was stopped.
    if interrupted {
        po_tools::jobs::drop_deferred();
    } else {
        for started in po_tools::jobs::start_deferred() {
            if let Err(err) = started {
                mirror.push(po_wire::Event::Error { text: err });
            }
        }
    }
    // What found no safe point is applied now, before the next turn.
    for line in std::mem::take(&mut waiting.deferred) {
        let _ = command(agent, host, &line).await;
    }
    let error = match &finished {
        Some(Err(err)) if !interrupted => Some(err.to_string()),
        _ => None,
    };
    mirror.turn_ended(interrupted, error, started.elapsed().as_secs_f64());
    if first_exchange
        && !interrupted
        && !agent.is_paused()
        && let Some(job) = agent.title_job()
        && let Some(title) = job.await
    {
        agent.title = Some(title);
    }
    host.after_turn(agent);
    mirror.sync(agent.session_key.as_deref(), &agent.session.messages, &agent.session.archive);
    publish(agent, waiting, false);
    closing
}

// ---------------------------------------------------------------------------------------------
// Po Labs' host: Po Labs on its own, whatever session is open.

/// This Po is Po Labs' host (`po --labs-host`, started by Po's service): Po Labs runs here, one
/// request at a time, each in a session of its own, when the PC is free.
pub static LABS_HOST: AtomicBool = AtomicBool::new(false);
/// The user paused it (from the phone or a session).
static LABS_PAUSED: AtomicBool = AtomicBool::new(false);
/// The user asked it to go now, without waiting for the PC to be idle long enough.
static LABS_LAUNCHED: AtomicBool = AtomicBool::new(false);

/// Po Labs as the host publishes it: the notebook, and what it does.
fn host_labs_state(busy: bool) -> po_wire::LabsState {
    let book = po_tui::labs::Notebook::load();
    let mut state = po_tui::labs_notebook_state(&book);
    state.state = if busy {
        "working"
    } else if LABS_PAUSED.load(Ordering::Relaxed) {
        "paused"
    } else {
        "idle"
    }
    .to_owned();
    state.task = book.trial.as_ref().map(|t| t.summary.clone()).or_else(|| book.current().map(|i| i.summary.clone()));
    state.ask = book.awaiting_verdict().then(|| "verdict".to_owned());
    state
}

/// Another session is at work on this PC (a turn running): Po Labs does not start a request then.
async fn others_busy(http: &reqwest::Client) -> bool {
    for live in crate::service::live_sessions().into_iter().filter(|l| l.kind != "labs" && l.pid != std::process::id()) {
        let Ok(response) = http.get(format!("{}/info", live.url())).timeout(Duration::from_millis(1200)).send().await else { continue };
        if let Ok(info) = response.json::<serde_json::Value>().await
            && info["busy"].as_bool().unwrap_or(false)
        {
            return true;
        }
    }
    false
}

/// A server with several slots that has one free: Po Labs can work beside the sessions there.
async fn free_parallel_slot(http: &reqwest::Client, slots: &[(String, usize)]) -> bool {
    for (endpoint, count) in slots.iter().filter(|(_, count)| *count >= 2) {
        let root = endpoint.trim_end_matches('/').trim_end_matches("/v1");
        let Ok(response) = http.get(format!("{root}/slots")).timeout(Duration::from_millis(1200)).send().await else { continue };
        let busy = response.json::<serde_json::Value>().await.ok().and_then(|v| v.as_array().map(|a| a.iter().filter(|s| s["is_processing"].as_bool() == Some(true)).count()));
        if busy.is_some_and(|busy| busy < *count) {
            return true;
        }
    }
    false
}

/// Whether Po Labs may start (or go on with) a request now: not paused, the engine not held by a
/// script, enough memory left, no other session at work (unless its server has a slot free for
/// Labs beside it), and the PC idle long enough - unless the user launched it.
async fn may_start(http: &reqwest::Client, quiet_since: &mut Instant, slots: &[(String, usize)]) -> bool {
    if LABS_PAUSED.load(Ordering::Relaxed) || !crate::labs::enabled() || po_local::hold::active().is_some() {
        return false;
    }
    // A build of Po takes gigabytes: not started when the PC is short of memory.
    if po_local::hardware::memory().1 < crate::guardian::RAM_FLOOR_MIB {
        return false;
    }
    if others_busy(http).await && !free_parallel_slot(http, slots).await {
        *quiet_since = Instant::now();
        return false;
    }
    if LABS_LAUNCHED.load(Ordering::Relaxed) {
        return true;
    }
    let minutes = po_tui::labs::idle_minutes();
    minutes > 0 && quiet_since.elapsed() >= Duration::from_secs(minutes * 60)
}

/// An action on Po Labs, from the phone (through the service) or a session (through the
/// notebook): the same paths as the terminal's buttons. `restart`: the host's own binary was
/// replaced (a change kept), it ends so that the service starts it again on the new one.
async fn host_action(action: &str, id: Option<u32>, text: Option<&str>, labs: &mut Option<Agent>, restart: &mut bool) -> (String, bool) {
    use po_tui::labs::Notebook;
    use po_i18n::t;
    if let Some(done) = po_tui::labs_order(action, id, text) {
        return match done {
            Ok(said) => (said, false),
            Err(err) => (err, true),
        };
    }
    let book = Notebook::load();
    let trial = book.trial.clone().filter(|_| book.awaiting_verdict());
    let failed = |err: String| (err, true);
    match (action, id, text) {
        ("add", _, Some(summary)) => {
            let _ = Notebook::modify(|b| b.add(summary, "idea", false));
            (t!("tui.labs.request_added").to_owned(), false)
        }
        ("drop", Some(id), _) => {
            let _ = Notebook::modify(|b| b.set_status(id, po_tui::labs::Status::Dropped));
            (t!("tui.labs.request_dropped").to_owned(), false)
        }
        ("launch" | "resume" | "take_hand", _, _) => {
            LABS_PAUSED.store(false, Ordering::Relaxed);
            LABS_LAUNCHED.store(true, Ordering::Relaxed);
            (t!("labs.going").to_owned(), false)
        }
        ("pause" | "stop", _, _) => {
            LABS_PAUSED.store(true, Ordering::Relaxed);
            LABS_LAUNCHED.store(false, Ordering::Relaxed);
            (t!("tui.labs.pausing_parallel").to_owned(), false)
        }
        ("later", _, _) => (t!("common.done").to_owned(), false),
        ("adjust", _, Some(remark)) => {
            let _ = Notebook::modify(|b| b.revise(remark));
            (t!("tui.labs.revise_sent", text = remark), false)
        }
        ("keep", _, _) => {
            let Some(trial) = trial else { return failed(t!("labs.test.none").to_owned()) };
            if trial.binary.is_some() {
                if let Err(err) = crate::labs::install_trial(&trial) {
                    return failed(err);
                }
                *restart = true;
            }
            let _ = Notebook::modify(|b| b.keep_trial());
            *labs = None;
            (t!("tui.labs.kept", summary = trial.summary), false)
        }
        ("undo", _, _) => {
            let Some(trial) = trial else { return failed(t!("labs.test.none").to_owned()) };
            if let Err(err) = crate::labs::undo_trial(&trial).await {
                return failed(t!("tui.labs.undo_failed", err = err));
            }
            let _ = Notebook::modify(|b| b.refuse_trial());
            *labs = None;
            // Tried apart, it was never installed: nothing restarts.
            (if trial.binary.is_some() { t!("tui.labs.undone_apart") } else { t!("tui.labs.undone") }.to_owned(), false)
        }
        ("park", _, _) => {
            let Some(trial) = trial.filter(|t| t.binary.is_some()) else { return failed(t!("tui.labs.park_unavailable").to_owned()) };
            if let Err(err) = crate::labs::park_trial(&trial).await {
                return failed(t!("tui.labs.park_failed", err = err));
            }
            let _ = Notebook::modify(|b| b.park_trial());
            *labs = None;
            (t!("tui.labs.parked").to_owned(), false)
        }
        ("parked_resume", _, Some(head)) => {
            if book.trial.is_some() {
                return failed(t!("tui.labs.unpark_busy").to_owned());
            }
            let Some(parked) = book.parked(head).cloned() else { return failed(t!("tui.labs.parked_gone").to_owned()) };
            match crate::labs::unpark_trial(&parked).await {
                Ok((base, new_head, binary)) => {
                    let _ = Notebook::modify(|b| b.unpark(head, &base, &new_head, binary));
                    (t!("tui.labs.unparked", summary = parked.summary), false)
                }
                Err(err) => failed(t!("tui.labs.unpark_failed", err = err)),
            }
        }
        ("parked_drop", _, Some(head)) => {
            let Some(parked) = book.parked(head).cloned() else { return failed(t!("tui.labs.parked_gone").to_owned()) };
            crate::labs::drop_parked(&parked);
            let _ = Notebook::modify(|b| b.drop_parked(head));
            (t!("tui.labs.parked_dropped", summary = parked.summary), false)
        }
        _ => failed(t!("tui.labs.remote_unknown", action = action)),
    }
}

/// Runs Po Labs on its own: the service starts this when Po Labs is on. One request at a time, in
/// the user's order, each in a fresh session tied to it (followed live by the phone through this
/// session's mirror); a change waits for the verdict, given from the phone or any session.
pub async fn run_labs(
    main: &mut Agent,
    host: &mut impl Host,
    mut approvals: mpsc::UnboundedReceiver<ApprovalRequest>,
    mut questions: mpsc::UnboundedReceiver<QuestionRequest>,
) -> Result<(), String> {
    use po_tui::labs::{HOST_SESSION, Notebook};
    let workspace = crate::labs::workspace();
    let (tx, mut requests) = mpsc::unbounded_channel::<control::Request>();
    let _server = control::start_as(workspace, tx, "labs").await.map_err(|e| e.to_string())?;
    let (monitor_tx, mut monitor) = mpsc::unbounded_channel();
    let mirror = control::mirror();
    let http = reqwest::Client::new();
    let mut waiting = Waiting::default();
    let commands: Vec<(String, String)> = Vec::new();
    let mut labs: Option<Agent> = None;
    let mut restart = false;
    let mut quiet_since = Instant::now();
    let mut beat = Instant::now() - Duration::from_secs(60);
    let mut idle_publish = Instant::now() - Duration::from_secs(60);
    // After a turn that ended at once without a change (no model answering, an error), Po Labs
    // waits before trying again instead of hammering the engine.
    let mut cooldown: Option<Instant> = None;
    // Po reinstalled (a new version, a change kept): the host steps down between two turns and the
    // service starts it again from the new binary.
    let stamp = || std::fs::metadata(crate::labs::installed_binary()).and_then(|m| m.modified()).ok();
    let born = stamp();
    let mut looked = Instant::now();
    loop {
        if looked.elapsed() >= Duration::from_secs(30) {
            looked = Instant::now();
            if born.is_some() && stamp() != born {
                break;
            }
        }
        if beat.elapsed() >= Duration::from_secs(2) {
            let lease = po_tui::labs::claim(HOST_SESSION, "Po Labs", false, "", true);
            if lease.is_ok_and(|l| l.session != HOST_SESSION) {
                // A session is at work on Po Labs the old way (an older Po): it finishes there first.
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
            beat = Instant::now();
        }
        // What sessions asked through the notebook.
        let asked = Notebook::modify(|b| b.take_asked()).map(|(_, asked)| asked).unwrap_or_default();
        for asked in asked {
            host_action(&asked.action, asked.id, asked.text.as_deref(), &mut labs, &mut restart).await;
        }
        if restart {
            break;
        }
        let book = Notebook::load();
        let adjusting = book.trial.as_ref().is_some_and(|t| !t.revisions.is_empty());
        let has_work = adjusting || (book.trial.is_none() && book.current().is_some());
        let cooling = cooldown.is_some_and(|until| Instant::now() < until);
        let slots: Vec<(String, usize)> = main.server_slot_counts().map(|(e, c)| (e.to_owned(), c)).collect();
        if has_work && !cooling && may_start(&http, &mut quiet_since, &slots).await {
            // A new request (or none open yet): a fresh session tied to it.
            if labs.as_ref().is_none_or(|a| book.session.is_none() || a.session_key != book.session) {
                labs = host.labs_agent(main);
                if let Some(agent) = labs.as_mut() {
                    // Its title names the request: what the phone shows when following it.
                    if let Some(item) = book.current() {
                        agent.title = Some(format!("Po Labs · #{} {}", item.id, item.summary));
                    }
                    agent.set_subagent_monitor(monitor_tx.clone());
                    mirror.sync(agent.session_key.as_deref(), &agent.session.messages, &agent.session.archive);
                }
            }
            if let Some(agent) = labs.as_mut() {
                let prompt = po_tui::labs_prompt(&book, agent);
                let activity = book.current().map(|i| format!("#{} {}", i.id, i.summary)).unwrap_or_default();
                let _ = po_tui::labs::claim(HOST_SESSION, "Po Labs", true, &activity, true);
                let started = Instant::now();
                let closing = turn(agent, host, prompt.as_deref(), &mut requests, &mut approvals, &mut questions, &mut monitor, &mut waiting, &commands).await;
                let _ = po_tui::labs::claim(HOST_SESSION, "Po Labs", false, "", true);
                if closing {
                    break;
                }
                if started.elapsed() < Duration::from_secs(15) && Notebook::load().trial.is_none() {
                    cooldown = Some(Instant::now() + Duration::from_secs(60));
                    LABS_LAUNCHED.store(false, Ordering::Relaxed);
                }
                // A request done or a change on trial: back to waiting for the next free moment.
                if Notebook::load().trial.is_some() {
                    LABS_LAUNCHED.store(false, Ordering::Relaxed);
                }
                continue;
            }
        }
        if idle_publish.elapsed() >= Duration::from_secs(2) {
            idle_publish = Instant::now();
            match labs.as_ref() {
                Some(agent) => publish(agent, &waiting, false),
                None => publish(main, &waiting, false),
            }
        }
        tokio::select! {
            request = requests.recv() => {
                let Some(request) = request else { break };
                let reply = match request.action {
                    Action::Input(po_wire::Input::Labs { action, id, text }) => host_action(&action, id, text.as_deref(), &mut labs, &mut restart).await,
                    Action::Input(po_wire::Input::Pause | po_wire::Input::Interrupt) => host_action("pause", None, None, &mut labs, &mut restart).await,
                    Action::Input(po_wire::Input::Resume) => host_action("resume", None, None, &mut labs, &mut restart).await,
                    // A remark typed in Po Labs' own conversation adjusts the change on trial.
                    Action::Prompt(text) => host_action("adjust", None, Some(&text), &mut labs, &mut restart).await,
                    Action::Close => {
                        let _ = request.reply.send((po_i18n::t!("tui.control.closing").to_owned(), false));
                        break;
                    }
                    Action::Commands => (commands_json(&commands), false),
                    Action::Menu(_) => (menu_json(None), false),
                    _ => (control::mirror().info().to_string(), false),
                };
                let _ = request.reply.send(reply);
                idle_publish = Instant::now() - Duration::from_secs(60);
            }
            Some(update) = monitor.recv() => mirror.subagent(&update),
            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
        }
    }
    po_tui::labs::release(HOST_SESSION);
    mirror.push(po_wire::Event::Closed);
    tokio::time::sleep(Duration::from_millis(300)).await;
    Ok(())
}

#[cfg(test)]
mod parallel_slots {
    /// A server answering `/slots` with `body`, once per connection.
    async fn serve(body: &'static str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = socket.read(&mut buf).await;
                let reply = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        format!("http://{address}/v1")
    }

    /// Labs works beside the sessions only on a server with several slots and one of them free.
    #[tokio::test]
    async fn labs_goes_beside_a_session_only_where_a_slot_is_free() {
        let http = reqwest::Client::new();
        let one_free = serve(r#"[{"id":0,"is_processing":true},{"id":1,"is_processing":false}]"#).await;
        let all_busy = serve(r#"[{"id":0,"is_processing":true},{"id":1,"is_processing":true}]"#).await;
        assert!(super::free_parallel_slot(&http, &[(one_free.clone(), 2)]).await);
        assert!(!super::free_parallel_slot(&http, &[(all_busy, 2)]).await);
        assert!(!super::free_parallel_slot(&http, &[(one_free, 1)]).await, "a single slot is never shared");
        assert!(!super::free_parallel_slot(&http, &[]).await);
    }
}
