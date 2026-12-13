//! Commands Po leaves running on their own: a watchdog, a server, a long generation. Started
//! detached from Po - out of the tree its tools' commands are stopped with - they outlive the
//! session, and Po itself if it stops or crashes: a watchdog that may stop the local engine must
//! still be there to start it again.
//!
//! Each one has a record and a log in Po's `jobs` folder, shared by every session of the
//! machine: any of them, the terminal's list (↓) or the phone, sees them, reads their output and
//! stops them, its child processes included.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// An ended job is kept this long, for its output to be read, then forgotten.
const KEEP_ENDED_SECS: u64 = 24 * 3600;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Job {
    /// Short and stable: what the model, the list and the phone name it by.
    pub id: String,
    pub command: String,
    /// What it is for, in a few words (the model's description, else the command's start).
    #[serde(default)]
    pub label: String,
    pub cwd: String,
    pub pid: u32,
    /// Seconds since the epoch.
    pub started: u64,
    /// The process's own start time as the system knows it: a pid used again by another
    /// program is not taken for this job.
    #[serde(default)]
    pub created: u64,
    /// The session that started it.
    #[serde(default)]
    pub session: Option<String>,
    /// Its exit code, when a Po saw it end.
    #[serde(default)]
    pub exit: Option<i32>,
    /// When it ended or was stopped, as far as Po knows.
    #[serde(default)]
    pub ended: Option<u64>,
    /// Stopped on request.
    #[serde(default)]
    pub stopped: bool,
    /// The Po process that started it: that session is woken when it ends.
    #[serde(default)]
    pub owner: Option<u32>,
}

/// Where a job stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    /// Ended by itself; its code when known (a Po saw it end, or the shell wrote it).
    Ended(Option<i32>),
    Stopped,
}

impl State {
    pub fn running(self) -> bool {
        self == State::Running
    }

    /// One word for the wire: "running", "done", "failed", "stopped", "ended".
    pub fn word(self) -> &'static str {
        match self {
            State::Running => "running",
            State::Ended(Some(0)) => "done",
            State::Ended(Some(_)) => "failed",
            State::Ended(None) => "ended",
            State::Stopped => "stopped",
        }
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// The folder of the records and logs: `%APPDATA%\po\jobs` (`~/.config/po/jobs` elsewhere);
/// `PO_JOBS_DIR` names another one, for tests and trials.
pub fn dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("PO_JOBS_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    std::env::var_os("APPDATA").map(PathBuf::from).or_else(dirs::config_dir).map(|d| d.join("po").join("jobs"))
}

fn record_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.json"))
}

/// The file its output goes to.
pub fn log_path(id: &str) -> Option<PathBuf> {
    dir().map(|d| d.join(format!("{id}.log")))
}

/// The file a POSIX shell writes its exit code to, when Po is no longer there to see it.
fn code_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.code"))
}

fn save(dir: &Path, job: &Job) -> std::io::Result<()> {
    // Written beside, then put in place: read while it was rewritten, a job left the list.
    static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let beside = dir.join(format!("{}.{}-{n}.tmp", job.id, std::process::id()));
    std::fs::write(&beside, serde_json::to_string_pretty(job)?)?;
    std::fs::rename(&beside, record_path(dir, &job.id)).inspect_err(|_| {
        let _ = std::fs::remove_file(&beside);
    })
}

/// A new id: four hex digits from the clock and the process, `j` in front so that it reads as a
/// name, never as a number.
fn new_id(dir: &Path) -> String {
    let seed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as u64 ^ (u64::from(std::process::id()) << 16);
    let mut n = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 48;
    loop {
        let id = format!("j{:04x}", n & 0xffff);
        if !record_path(dir, &id).exists() {
            return id;
        }
        n = n.wrapping_add(1);
    }
}

/// The first line of a command, short: a label when none was given.
pub fn short(command: &str, max: usize) -> String {
    let line = command.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if line.chars().count() <= max { line.to_owned() } else { format!("{}…", line.chars().take(max.saturating_sub(1)).collect::<String>()) }
}

/// Starts `command` with the session's shell, detached from Po: its own console, its own
/// process group, out of Po's jobs - nothing that ends Po ends it. Its output goes to its log.
pub fn start(command: &str, cwd: &Path, label: &str, session: Option<String>) -> Result<Job, String> {
    let dir = dir().ok_or("no folder for Po's jobs")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    prune(&dir);
    let id = new_id(&dir);
    let log = std::fs::File::create(dir.join(format!("{id}.log"))).map_err(|e| e.to_string())?;
    let err = log.try_clone().map_err(|e| e.to_string())?;
    let shell = crate::shell::detected_shell();
    // A POSIX shell writes how it ended: read when no Po was there to see it.
    let posix = shell.args == ["-c"];
    let script = if posix {
        let code = code_path(&dir, &id).to_string_lossy().replace('\\', "/").replace('\'', "'\\''");
        // The shell ends with the command's code, not the `printf`'s (always 0): a failed
        // generation used to be told as done.
        format!("{command}\npo_code=$?\nprintf '%s' \"$po_code\" > '{code}'\nexit $po_code")
    } else {
        command.to_owned()
    };
    let build = |breakaway: bool| {
        let mut process = std::process::Command::new(&shell.program);
        process
            .args(shell.args)
            .arg(&script)
            // A job outlives the turn: what it runs may pause the engine (`po hold`).
            .env_remove(crate::shell::FOREGROUND_MARK)
            // Said to what it runs: `po load` started from it hands the engine to a process
            // outside the job, which would otherwise kill the engine with the script.
            .env(JOB_MARK, &id)
            .current_dir(cwd)
            .stdin(std::process::Stdio::null())
            .stdout(log.try_clone().map(std::process::Stdio::from).unwrap_or_else(|_| std::process::Stdio::null()))
            .stderr(err.try_clone().map(std::process::Stdio::from).unwrap_or_else(|_| std::process::Stdio::null()));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
            let mut flags = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;
            if breakaway {
                flags |= CREATE_BREAKAWAY_FROM_JOB;
            }
            process.creation_flags(flags);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let _ = breakaway;
            process.process_group(0);
        }
        process
    };
    // Out of the job Po may run in (a terminal that closes its tree with it), when that job
    // allows it; else inside, as any program started from Po.
    let mut child = match build(true).spawn() {
        Ok(child) => child,
        Err(_) => build(false).spawn().map_err(|e| format!("cannot start: {e}"))?,
    };
    #[cfg(windows)]
    let created = {
        use std::os::windows::io::AsRawHandle;
        let handle = child.as_raw_handle();
        // Its own named job: stopping it reaches every process it started, even from another
        // Po, after this one is gone.
        win::adopt(&id, handle);
        win::creation_time(handle).unwrap_or(0)
    };
    #[cfg(not(windows))]
    let created = 0;
    let job = Job {
        id: id.clone(),
        command: command.to_owned(),
        label: if label.trim().is_empty() { short(command, 60) } else { label.trim().to_owned() },
        cwd: cwd.display().to_string(),
        pid: child.id(),
        started: now(),
        created,
        session,
        exit: None,
        ended: None,
        stopped: false,
        owner: Some(std::process::id()),
    };
    save(&dir, &job).map_err(|e| e.to_string())?;
    // While this Po lives, it sees the end and keeps the code. Dropping the child never stops it.
    std::thread::spawn(move || {
        if let Ok(status) = child.wait()
            && let Some(mut seen) = load(&dir, &id)
            && seen.ended.is_none()
        {
            // What the command itself ended with, when its shell wrote it.
            let written = std::fs::read_to_string(code_path(&dir, &id)).ok().and_then(|c| c.trim().parse::<i32>().ok());
            seen.exit = written.or(status.code());
            seen.ended = Some(now());
            let _ = save(&dir, &seen);
        }
    });
    Ok(job)
}

fn load(dir: &Path, id: &str) -> Option<Job> {
    serde_json::from_str(&std::fs::read_to_string(record_path(dir, id)).ok()?).ok()
}

/// Jobs to start once the turn is over (`bash` with `after_turn`): command, folder, label.
static DEFERRED: std::sync::Mutex<Vec<(String, PathBuf, String)>> = std::sync::Mutex::new(Vec::new());

/// Keeps a job to start when the turn ends: the last thing the turn does, after all it said.
/// `false` when the same command, in the same folder, is already kept: it would start twice (a
/// model that did not see it kept asked again, and two identical generations ran, 2026-12-01).
pub fn defer(command: &str, cwd: &Path, label: &str) -> bool {
    let mut kept = DEFERRED.lock().unwrap_or_else(|e| e.into_inner());
    if kept.iter().any(|(c, d, _)| c.trim() == command.trim() && d == cwd) {
        return false;
    }
    kept.push((command.to_owned(), cwd.to_path_buf(), label.to_owned()));
    true
}

/// The jobs kept for the end of the turn, by their label (else their command).
pub fn deferred() -> Vec<String> {
    DEFERRED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(command, _, label)| if label.trim().is_empty() { short(command, 60) } else { label.trim().to_owned() })
        .collect()
}

/// The turn is over: its deferred jobs start, in the order asked.
pub fn start_deferred() -> Vec<Result<Job, String>> {
    let pending = std::mem::take(&mut *DEFERRED.lock().unwrap_or_else(|e| e.into_inner()));
    pending.into_iter().map(|(command, cwd, label)| start(&command, &cwd, &label, None)).collect()
}

/// The turn was stopped: its deferred jobs do not start. Returns how many there were.
pub fn drop_deferred() -> usize {
    std::mem::take(&mut *DEFERRED.lock().unwrap_or_else(|e| e.into_inner())).len()
}

/// The job named `id`.
pub fn get(id: &str) -> Option<Job> {
    load(&dir()?, id.trim())
}

/// Where `job` stands now.
pub fn state(job: &Job) -> State {
    if job.stopped {
        return State::Stopped;
    }
    if job.ended.is_some() {
        return State::Ended(job.exit);
    }
    if alive(job) {
        return State::Running;
    }
    // Ended with no Po to see it: the code the shell wrote, if it could.
    let code = dir()
        .and_then(|d| std::fs::read_to_string(code_path(&d, &job.id)).ok())
        .and_then(|c| c.trim().parse::<i32>().ok());
    State::Ended(code)
}

/// Every job known, the running ones first, then the most recent.
pub fn list() -> Vec<(Job, State)> {
    let Some(dir) = dir() else { return Vec::new() };
    prune(&dir);
    let Ok(entries) = std::fs::read_dir(&dir) else { return Vec::new() };
    let mut jobs: Vec<(Job, State)> = entries
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_str::<Job>(&std::fs::read_to_string(e.path()).ok()?).ok())
        .map(|job| {
            let state = state(&job);
            (job, state)
        })
        .collect();
    jobs.sort_by(|(a, sa), (b, sb)| sb.running().cmp(&sa.running()).then(b.started.cmp(&a.started)));
    jobs
}

/// The jobs this process started (`owner`): those its session tells the start and the end of.
/// Another session's - started in another project, or by the service - are not its news: a
/// session opened beside a running one told the end of the other's script (2026-12-11).
pub fn mine() -> Vec<(Job, State)> {
    let me = Some(std::process::id());
    list().into_iter().filter(|(job, _)| job.owner == me).collect()
}

/// The running jobs of a Po that left its session to this one: their end is told here.
pub fn take_over(from: u32) {
    let Some(dir) = dir() else { return };
    for (mut job, state) in list() {
        if job.owner == Some(from) && state.running() {
            job.owner = Some(std::process::id());
            let _ = save(&dir, &job);
        }
    }
}

/// How many run now.
pub fn running() -> usize {
    list().iter().filter(|(_, s)| s.running()).count()
}

/// The end of its output: the last `lines` lines, at most 64 KiB read.
pub fn output(id: &str, lines: usize) -> Option<String> {
    let path = log_path(id.trim())?;
    let bytes = std::fs::read(&path).ok()?;
    let start = bytes.len().saturating_sub(64 * 1024);
    let text = String::from_utf8_lossy(&bytes[start..]).replace('\r', "");
    let all: Vec<&str> = text.lines().collect();
    Some(all[all.len().saturating_sub(lines)..].join("\n"))
}

/// Stops the job and what it started. Returns its label.
pub fn stop(id: &str) -> Result<String, String> {
    let dir = dir().ok_or("no folder for Po's jobs")?;
    // Said to the user as to the model: in the interface's language.
    let mut job = load(&dir, id.trim()).ok_or_else(|| po_i18n::t!("tui.jobs.unknown", id = id))?;
    if !state(&job).running() {
        return Err(po_i18n::t!("tui.jobs.not_running", id = job.id));
    }
    // Stopped is written first: the thread waiting for the process writes its end the moment it
    // falls, and read a record not yet marked stopped (it then said "ended", on Linux where the
    // kill is quick).
    job.stopped = true;
    job.ended = Some(now());
    // A record that cannot be written never keeps a runaway job running: the kill comes anyway,
    // the record tried again once the process is down.
    let saved = save(&dir, &job);
    #[cfg(windows)]
    {
        if !win::terminate(&job.id) {
            // Its job could not be reached: the process tree, as far as its links go.
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new("taskkill")
                .args(["/F", "/T", "/PID", &job.pid.to_string()])
                .creation_flags(0x0800_0000)
                .output();
        }
    }
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("kill").args(["-TERM", "--", &format!("-{}", job.pid)]).status();
    }
    if saved.is_err() {
        save(&dir, &job).map_err(|e| e.to_string())?;
    }
    Ok(job.label)
}

/// Forgets what ended long ago: its record, its log, its code.
fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let limit = now().saturating_sub(KEEP_ENDED_SECS);
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let Some(job) = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Job>(&t).ok()) else { continue };
        let ended = job.ended.or_else(|| (!alive(&job)).then_some(job.started));
        if ended.is_some_and(|at| at < limit) {
            for ext in ["json", "log", "code"] {
                let _ = std::fs::remove_file(dir.join(format!("{}.{ext}", job.id)));
            }
        }
    }
}

/// Whether a process with this pid runs on this machine.
/// Set in the environment of what a job runs: its id.
pub const JOB_MARK: &str = "PO_JOB";

pub fn process_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        win::alive(pid, 0)
    }
    #[cfg(unix)]
    {
        // Beyond i32, `kill` reads it as negative: -1 means every process (always "alive").
        if pid == 0 || pid > i32::MAX as u32 {
            return false;
        }
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
}

/// Whether its process still runs - the same process, not another one given its pid since.
fn alive(job: &Job) -> bool {
    #[cfg(windows)]
    {
        win::alive(job.pid, job.created)
    }
    #[cfg(unix)]
    {
        std::process::Command::new("kill")
            .args(["-0", &job.pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
}

/// How long it has run, or ran, in words a list reads at a glance: "45 s", "12 min", "3 h 05".
pub fn age(job: &Job) -> String {
    let secs = job.ended.unwrap_or_else(now).saturating_sub(job.started);
    match secs {
        0..60 => format!("{secs} s"),
        60..3600 => format!("{} min", secs / 60),
        _ => format!("{} h {:02}", secs / 3600, secs % 3600 / 60),
    }
}

/// The `jobs` tool: what the model started with `bash` and `background`, as the user's list
/// shows it - see it, read its output, stop it.
pub struct JobsTool;

#[async_trait::async_trait]
impl crate::Tool for JobsTool {
    fn name(&self) -> &str {
        "jobs"
    }

    fn spec(&self) -> po_core::ToolSpec {
        po_core::ToolSpec::new(
            "jobs",
            "The commands started with `bash` and `background`, which run detached from Po (they outlive the session \
             and a crash of Po): `list` them with where each stands, read the end of one's `output`, or `stop` one \
             with every process it started.",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["list", "output", "stop"]},
                    "id": {"type": "string", "description": "the job, for `output` and `stop` (e.g. j3fa2)"},
                    "lines": {"type": "integer", "description": "for `output`: how many last lines, 60 by default"}
                },
                "required": ["action"]
            }),
        )
    }

    fn permission(&self, input: &serde_json::Value) -> po_core::tool::Permission {
        // Seeing them only reads; stopping one acts on the machine, as a command does (refused
        // in plan mode, asked in builder mode).
        match input.get("action").and_then(serde_json::Value::as_str) {
            Some("stop") => po_core::tool::Permission::Ask,
            _ => po_core::tool::Permission::Allow,
        }
    }

    async fn run(&self, id: &str, input: serde_json::Value, ctx: &crate::ToolContext) -> po_core::ToolOutcome {
        let action = input.get("action").and_then(serde_json::Value::as_str).unwrap_or("list");
        let job_id = input.get("id").and_then(serde_json::Value::as_str).unwrap_or("").trim().to_owned();
        match action {
            "list" => {
                let jobs = list();
                // What waits for the end of the turn is listed too: not seeing it, a model asked
                // again for a job already kept, and it started twice (2026-12-01).
                let kept = deferred();
                if jobs.is_empty() && kept.is_empty() {
                    return po_core::ToolOutcome::ok(id, "no job");
                }
                let mut lines: Vec<String> = jobs
                    .iter()
                    .map(|(job, state)| format!("{} · {} · {} · {} · in {}", job.id, state.word(), age(job), job.label, job.cwd))
                    .collect();
                lines.extend(kept.iter().map(|label| format!("(not started yet) · starts when this turn ends · {label}")));
                po_core::ToolOutcome::ok(id, lines.join("\n"))
            }
            "output" if !job_id.is_empty() => {
                let lines = input.get("lines").and_then(serde_json::Value::as_u64).unwrap_or(60).clamp(1, 2000) as usize;
                match (get(&job_id), output(&job_id, lines)) {
                    (Some(job), Some(text)) => {
                        let head = format!("{} · {} · {}\n", job.id, state(&job).word(), age(&job));
                        po_core::ToolOutcome::ok(id, ctx.clamp(&(head + if text.is_empty() { "(no output yet)" } else { &text })))
                    }
                    _ => po_core::ToolOutcome::error(id, format!("no job {job_id}: `list` shows them")),
                }
            }
            "stop" if !job_id.is_empty() => match stop(&job_id) {
                Ok(label) => po_core::ToolOutcome::ok(id, format!("{job_id} ({label}) stopped, with what it started")),
                Err(err) => po_core::ToolOutcome::error(id, err),
            },
            "output" | "stop" => po_core::ToolOutcome::error(id, "give the job's `id` (`list` shows them)"),
            other => po_core::ToolOutcome::error(id, format!("unknown action \"{other}\": list, output or stop")),
        }
    }
}

#[cfg(windows)]
mod win {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, FILETIME, GetLastError, HANDLE};
    use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, OpenJobObjectW, TerminateJobObject};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    const JOB_OBJECT_TERMINATE: u32 = 0x0008;
    const STILL_ACTIVE: u32 = 259;

    fn name(id: &str) -> Vec<u16> {
        format!("Local\\po-job-{id}").encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Puts the process in a job named after `id`, which lives as long as one of its processes:
    /// another Po opens it by its name to stop them all.
    pub fn adopt(id: &str, process: std::os::windows::io::RawHandle) {
        let name = name(id);
        // SAFETY: a named job with default security; both handles are checked or alive.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), name.as_ptr());
            if job.is_null() {
                return;
            }
            AssignProcessToJobObject(job, process as HANDLE);
            // The handle is left open for the life of this Po, and closed by the system at its
            // exit: no limit kills the processes then, and the job and its name live on as long
            // as one of them runs.
        }
    }

    pub fn terminate(id: &str) -> bool {
        let name = name(id);
        // SAFETY: the name is a NUL-terminated wide string; the handle is checked and closed.
        unsafe {
            let job = OpenJobObjectW(JOB_OBJECT_TERMINATE, 0, name.as_ptr());
            if job.is_null() {
                return false;
            }
            let done = TerminateJobObject(job, 1) != 0;
            CloseHandle(job);
            done
        }
    }

    fn filetime(t: FILETIME) -> u64 {
        (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
    }

    pub fn creation_time(process: std::os::windows::io::RawHandle) -> Option<u64> {
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: the handle is alive (held by the caller), the four out-pointers are valid.
        let ok = unsafe { GetProcessTimes(process as HANDLE, &mut created, &mut exited, &mut kernel, &mut user) } != 0;
        ok.then(|| filetime(created))
    }

    /// When a process started, read from the system's own list: needs no right over it.
    #[cfg(target_pointer_width = "64")]
    fn listed_creation(pid: u32) -> Option<u64> {
        use windows_sys::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
        // SYSTEM_PROCESS_INFORMATION, 64-bit: the next entry's offset, the creation time, the pid.
        const CREATE_TIME: usize = 0x20;
        const PROCESS_ID: usize = 0x50;
        let mut buffer: Vec<u64> = vec![0; 128 * 1024];
        let bytes = loop {
            let size = buffer.len() * 8;
            let mut needed = 0u32;
            // SAFETY: the buffer is writable over `size` bytes, aligned on 8.
            let status = unsafe { NtQuerySystemInformation(SystemProcessInformation, buffer.as_mut_ptr().cast(), size as u32, &mut needed) };
            if status >= 0 {
                break size;
            }
            if size >= 64 * 1024 * 1024 {
                return None;
            }
            buffer.resize(buffer.len() * 2, 0);
        };
        let word = |at: usize| (at + 8 <= bytes).then(|| buffer[at / 8]);
        let mut entry = 0;
        loop {
            if word(entry + PROCESS_ID)? == u64::from(pid) {
                return word(entry + CREATE_TIME);
            }
            match word(entry)? as u32 as usize {
                0 => return None,
                next => entry += next,
            }
        }
    }

    #[cfg(not(target_pointer_width = "64"))]
    fn listed_creation(_pid: u32) -> Option<u64> {
        None
    }

    pub fn alive(pid: u32, created: u64) -> bool {
        // SAFETY: the handle is checked, read, and closed once.
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                // Refused is not gone: a Po started as administrator, or over SSH (always elevated
                // for an administrator's account), does not let itself be opened by one that is
                // not - the service took each of those sessions for dead and hid it from the phone.
                return GetLastError() == ERROR_ACCESS_DENIED && (created == 0 || listed_creation(pid) == Some(created));
            }
            let mut code = 0u32;
            let running = GetExitCodeProcess(process, &mut code) != 0 && code == STILL_ACTIVE;
            let same = created == 0 || creation_time(process as _) == Some(created);
            CloseHandle(process);
            running && same
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_system_list_tells_the_same_creation_time_as_the_process() {
            use std::os::windows::io::AsRawHandle;
            let mut child = std::process::Command::new("cmd").args(["/c", "pause"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn().unwrap();
            assert_eq!(listed_creation(child.id()), creation_time(child.as_raw_handle()));
            let _ = child.kill();
            let _ = child.wait();
        }

        /// The kernel's own process can be opened by nobody: it runs all the same.
        #[test]
        fn a_process_that_refuses_to_be_opened_is_not_a_dead_one() {
            let refused = unsafe {
                let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, 4);
                if handle.is_null() { GetLastError() == ERROR_ACCESS_DENIED } else { CloseHandle(handle); false }
            };
            if refused {
                assert!(alive(4, 0));
                assert!(!alive(4, 1), "another start than the one recorded: another process");
            }
            assert!(!alive(0xFFFF_FFF0, 0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn scratch() -> (std::sync::MutexGuard<'static, ()>, tempfile::TempDir) {
        let guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: the tests that set it are serialised by ENV.
        unsafe { std::env::set_var("PO_JOBS_DIR", dir.path()) };
        (guard, dir)
    }

    fn wait_for(mut done: impl FnMut() -> bool) -> bool {
        for _ in 0..600 {
            if done() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        false
    }

    /// A job that fails is known as failed, with its own code (not its shell's last `printf`).
    #[test]
    fn a_failing_job_keeps_its_code() {
        let (_guard, dir) = scratch();
        let job = start("echo about to fail
false", dir.path(), "", None).unwrap();
        assert!(wait_for(|| matches!(state(&get(&job.id).unwrap()), State::Ended(Some(_)))), "it ends");
        assert_eq!(state(&get(&job.id).unwrap()), State::Ended(Some(1)));
    }

    /// A job runs on its own, writes its log, and its end and code are known.
    #[test]
    fn a_job_runs_detached_and_its_output_and_end_are_known() {
        let (_guard, dir) = scratch();
        let job = start("echo hello from the job", dir.path(), "", Some("s1".into())).unwrap();
        assert!(job.id.starts_with('j'));
        assert_eq!(job.label, "echo hello from the job");
        assert!(wait_for(|| matches!(state(&get(&job.id).unwrap()), State::Ended(_))), "it ends");
        assert_eq!(state(&get(&job.id).unwrap()), State::Ended(Some(0)));
        assert!(output(&job.id, 10).unwrap().contains("hello from the job"));
        assert_eq!(list().len(), 1);
        assert_eq!(running(), 0);
    }

    /// A session's news are its own jobs: one another Po started (another session, the service)
    /// is listed, not among this process's.
    #[test]
    fn mine_leaves_out_another_processs_jobs() {
        let (_guard, dir) = scratch();
        let own = start("echo mine", dir.path(), "", None).unwrap();
        let mut other = start("echo theirs", dir.path(), "", None).unwrap();
        // Their end written down: the thread that does it would write over what follows.
        assert!(wait_for(|| [&own, &other].iter().all(|j| get(&j.id).is_some_and(|j| j.ended.is_some()))), "both end");
        other = get(&other.id).unwrap();
        other.owner = Some(std::process::id() + 1);
        save(dir.path(), &other).unwrap();
        assert_eq!(list().len(), 2);
        assert_eq!(mine().into_iter().map(|(j, _)| j.id).collect::<Vec<_>>(), vec![own.id]);
    }

    /// A job that runs is stopped, with what it started, and says so.
    #[test]
    fn a_running_job_is_stopped_with_its_children() {
        let (_guard, dir) = scratch();
        let job = start("sleep 30", dir.path(), "a long wait", None).unwrap();
        assert!(wait_for(|| state(&get(&job.id).unwrap()).running()));
        assert_eq!(running(), 1);
        assert_eq!(stop(&job.id).unwrap(), "a long wait");
        assert_eq!(state(&get(&job.id).unwrap()), State::Stopped);
        assert!(stop(&job.id).is_err(), "stopped once");
        assert!(wait_for(|| !alive(&get(&job.id).unwrap())), "its process is gone");
    }

    /// The model's path: `bash` with `background` starts a job and returns at once; `jobs`
    /// lists it, reads its output and stops it.
    #[tokio::test]
    // The lock only serialises the tests that point PO_JOBS_DIR elsewhere.
    #[allow(clippy::await_holding_lock)]
    async fn bash_in_the_background_starts_a_job_that_jobs_lists_reads_and_stops() {
        use crate::Tool;
        let (_guard, dir) = scratch();
        let ctx = crate::ToolContext::new(crate::Workspace::new(dir.path()));
        let started = crate::shell::BashTool
            .run("b", serde_json::json!({"command": "echo watching; sleep 30", "background": true, "description": "a watchdog"}), &ctx)
            .await;
        assert!(!started.is_error, "{}", started.content);
        let id = list().first().map(|(job, _)| job.id.clone()).expect("a job");
        assert!(started.content.contains(&id) && started.content.contains("detached"), "{}", started.content);

        let listed = JobsTool.run("l", serde_json::json!({"action": "list"}), &ctx).await;
        assert!(listed.content.contains("running") && listed.content.contains("a watchdog"), "{}", listed.content);
        assert!(wait_for(|| output(&id, 5).is_some_and(|o| o.contains("watching"))));
        let read = JobsTool.run("o", serde_json::json!({"action": "output", "id": &id}), &ctx).await;
        assert!(read.content.contains("watching"), "{}", read.content);
        assert_eq!(JobsTool.permission(&serde_json::json!({"action": "stop", "id": &id})), po_core::tool::Permission::Ask);
        let stopped = JobsTool.run("s", serde_json::json!({"action": "stop", "id": &id}), &ctx).await;
        assert!(!stopped.is_error, "{}", stopped.content);
        assert_eq!(state(&get(&id).unwrap()), State::Stopped);
    }

    /// A job for the end of the turn starts nothing at once; it starts when the turn is over, or
    /// not at all when the turn was stopped.
    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn a_job_kept_for_the_end_of_the_turn_starts_only_then() {
        use crate::Tool;
        let (_guard, dir) = scratch();
        let ctx = crate::ToolContext::new(crate::Workspace::new(dir.path()));
        let input = serde_json::json!({"command": "echo generated", "background": true, "after_turn": true, "description": "a generation"});
        let kept = crate::shell::BashTool.run("b", input.clone(), &ctx).await;
        assert!(!kept.is_error && kept.content.contains("end your turn"), "{}", kept.content);
        assert!(list().is_empty(), "nothing runs during the turn");
        let listed = JobsTool.run("j", serde_json::json!({"action": "list"}), &ctx).await;
        assert!(listed.content.contains("starts when this turn ends") && listed.content.contains("a generation"), "{}", listed.content);
        let again = crate::shell::BashTool.run("b", input.clone(), &ctx).await;
        assert!(again.content.contains("already kept"), "{}", again.content);
        let started = start_deferred();
        assert_eq!(started.len(), 1);
        assert_eq!(list().len(), 1, "started once the turn is over");
        assert_eq!(list()[0].0.label, "a generation");
        crate::shell::BashTool.run("b", input, &ctx).await;
        assert_eq!(drop_deferred(), 1, "a stopped turn starts none");
        assert!(start_deferred().is_empty());
    }

    #[test]
    fn a_long_command_reads_as_its_first_line() {
        assert_eq!(short("\n  python watchdog.py --once\nmore", 60), "python watchdog.py --once");
        assert_eq!(short("abcdefghij", 5), "abcd…");
    }
}
