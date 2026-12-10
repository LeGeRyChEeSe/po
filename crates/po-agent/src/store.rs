//! Session persistence.
//!
//! An agent session represents real work: files read, decisions made, a budget spent. Losing
//! it because a terminal closed is a regression compared with any editor. We therefore save the
//! full history, the accounting and the budget mode, so that one can resume exactly where one
//! left off.
//!
//! Two choices guide the implementation:
//! - the format is readable, versioned JSON: a session must remain usable after an update, and
//!   inspectable by hand when something is off;
//! - writing goes through a renamed temporary file, so that an interruption at the wrong moment
//!   does not leave a truncated record in place of a valid one.

use std::path::{Path, PathBuf};

use po_core::{ContentBlock, Ledger, Message};
use serde::{Deserialize, Serialize};

use crate::Session;

/// Format version. Incremented whenever an old session stops being readable as is; lets us
/// refuse cleanly rather than misinterpret.
const FORMAT_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{}", io_text(.0))]
    Io(#[from] std::io::Error),
    #[error("{}", decode_text(.0))]
    Decode(#[from] serde_json::Error),
    #[error("{}", incompatible_text(.found, .expected))]
    Incompatible { found: u32, expected: u32 },
    #[error("{}", po_i18n::t!("agent.store.not_found"))]
    NotFound,
}

fn io_text(err: &std::io::Error) -> String {
    po_i18n::t!("agent.store.io", err = err)
}

fn decode_text(err: &serde_json::Error) -> String {
    po_i18n::t!("agent.store.decode", err = err)
}

fn incompatible_text(found: &u32, expected: &u32) -> String {
    po_i18n::t!("agent.store.incompatible", found = found, expected = expected)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedSession {
    pub version: u32,
    pub id: String,
    /// ISO 8601 timestamp, for sorting and display.
    pub saved_at: String,
    /// Working directory the session relates to: resuming a session in another project would
    /// make no sense, and the paths in the history would be misleading.
    pub workspace: String,
    pub system: String,
    pub messages: Vec<Message>,
    pub ledger: Ledger,
    pub budget_mode: Option<String>,
    /// First line of the first request: used as the title in the list.
    pub title: String,
    /// Session settings. Absent from sessions saved before they existed.
    #[serde(default)]
    pub settings: crate::SessionSettings,
    /// What compaction removed, for `recall`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub archive: Vec<Message>,
    /// What the server reported reading on the last call, kept so that a session resumed after a
    /// restart sizes its next requests as accurately as the one that was running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_base: Option<crate::session::PromptBase>,
    /// The turn was paused when saved: it resumes from there, with its paused subagents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<Vec<crate::PausedSubagent>>,
    /// The task goals the model set, each with its last verdict, so a resumed session still shows
    /// what it is working toward and what is proven.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub goals: Vec<crate::goals::Goal>,
    /// Whether all those goals were met.
    #[serde(default, skip_serializing_if = "is_false")]
    pub goals_verified: bool,
    /// Made by `po -p` (one message, no one at the keyboard - a script reporting): `--continue`
    /// never resumes it. A watchdog's report, saved a second before, took the user's place
    /// (2026-12-01).
    #[serde(default, skip_serializing_if = "is_false")]
    pub one_shot: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl SavedSession {
    pub fn from_session(session: &Session, workspace: &Path, budget_mode: Option<&str>) -> Self {
        Self {
            version: FORMAT_VERSION,
            id: generate_id(),
            saved_at: timestamp(),
            workspace: workspace.display().to_string(),
            system: session.system.clone(),
            messages: session.messages.clone(),
            ledger: session.ledger.clone(),
            budget_mode: budget_mode.map(str::to_owned),
            title: derive_title(&session.messages),
            settings: crate::SessionSettings::default(),
            archive: session.archive.clone(),
            prompt_base: session.base.clone(),
            paused: None,
            goals: Vec::new(),
            goals_verified: false,
            one_shot: false,
        }
    }

    /// A new conversation from this one: the user's first `users` messages - counted as the
    /// screens show them, a compaction summary aside - and what answered them, under an id of its
    /// own. The original stays as it is. `None` when the cut falls in the part compacted away.
    pub fn fork(&self, users: usize) -> Option<SavedSession> {
        let shown = |message: &Message| {
            if message.role != po_core::Role::User {
                return 0;
            }
            message
                .content
                .iter()
                .filter(|block| matches!(block, ContentBlock::Text { text } if !crate::session::is_summary(text) && !crate::session::typed_text(text).is_empty()))
                .count()
        };
        let archived: usize = self.archive.iter().map(shown).sum();
        let mut left = users.checked_sub(archived)?;
        let mut cut = self.messages.len();
        for (i, message) in self.messages.iter().enumerate() {
            let here = shown(message);
            if here > left {
                cut = i;
                break;
            }
            left -= here;
        }
        let mut copy = self.clone();
        copy.id = generate_id();
        copy.saved_at = timestamp();
        copy.messages.truncate(cut);
        copy.title = po_i18n::t!("agent.store.fork_title", title = self.title);
        // What belonged to the rest of the conversation does not come along.
        copy.paused = None;
        copy.prompt_base = None;
        copy.goals.clear();
        copy.goals_verified = false;
        copy.one_shot = false;
        Some(copy)
    }

    pub fn with_settings(mut self, settings: crate::SessionSettings) -> Self {
        self.settings = settings;
        self
    }

    /// Carries the task goals into the saved session, so a resume brings them back.
    pub fn with_goals(mut self, goals: Vec<crate::goals::Goal>, verified: bool) -> Self {
        self.goals = goals;
        self.goals_verified = verified;
        self
    }

    pub fn into_session(self) -> Session {
        let mut session = Session::new(self.system);
        session.messages = self.messages;
        session.ledger = self.ledger;
        session.archive = self.archive;
        session.base = self.prompt_base;
        session
    }

    /// Number of exchanges, for display in the list.
    pub fn exchange_count(&self) -> usize {
        self.messages
            .iter()
            .filter(|message| message.role == po_core::Role::User && !message.content.is_empty())
            .count()
    }
}

/// Title derived from the user's first request.
fn derive_title(messages: &[Message]) -> String {
    let first = messages
        .iter()
        .find(|message| message.role == po_core::Role::User)
        .map(|message| crate::session::typed_text(&message.visible_text()))
        .unwrap_or_default();

    let line = first.lines().next().unwrap_or("").trim();
    if line.is_empty() {
        return po_i18n::t!("agent.store.untitled").into();
    }
    // Cut on characters, not bytes: an accented title must not cause a slice panic.
    let truncated: String = line.chars().take(60).collect();
    if line.chars().count() > 60 {
        format!("{truncated}…")
    } else {
        truncated
    }
}

pub fn generate_id() -> String {
    // A readable, chronologically sorted identifier beats an opaque UUID when browsing the
    // directory by hand.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:x}", nanos)
}

fn timestamp() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Conversion without a calendar dependency: enough to sort and display.
    let days = seconds / 86_400;
    let rest = seconds % 86_400;
    let (year, month, day) = civil_from_days(days as i64);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        (rest % 3600) / 60,
        rest % 60
    )
}

/// Converts days-since-1970 to a civil date (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Two spellings of one folder. On Windows the case and the separator do not matter, and the
/// shell keeps the folder as typed: `cd d:\projets\po` then `po -c` found none of the sessions
/// saved from `D:\Projets\Po`.
fn same_folder(a: &str, b: &str) -> bool {
    let tidy = |p: &str| p.trim_end_matches(['\\', '/']).replace('\\', "/");
    if cfg!(windows) { tidy(a).eq_ignore_ascii_case(&tidy(b)) } else { tidy(a) == tidy(b) }
}

/// What a list of sessions shows of one, without its conversation: a session list (the phone's
/// cockpit, `/resume`, `po sessions`) needs a title, a date and a count, not the megabytes of
/// history behind them.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionSummary {
    pub id: String,
    pub saved_at: String,
    pub workspace: String,
    pub title: String,
    pub settings: crate::SessionSettings,
    pub one_shot: bool,
    exchanges: usize,
    path: PathBuf,
}

impl SessionSummary {
    fn of(saved: &SavedSession, path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            id: saved.id.clone(),
            saved_at: saved.saved_at.clone(),
            workspace: saved.workspace.clone(),
            title: saved.title.clone(),
            settings: saved.settings.clone(),
            one_shot: saved.one_shot,
            exchanges: saved.exchange_count(),
        }
    }

    /// Number of exchanges, as [`SavedSession::exchange_count`] counts them.
    pub fn exchange_count(&self) -> usize {
        self.exchanges
    }
}

/// A file's identity as last read: its summary is reused while neither changes. A save goes
/// through a rename, so any write - from this process or another - changes the time or the size.
type Stamp = (Option<std::time::SystemTime>, u64);

type SummaryCache = std::collections::HashMap<PathBuf, (Stamp, Option<SessionSummary>)>;

/// The summaries already read, by file (`None`: the file did not read as a session - it is not
/// read again either until it changes). The always-on service lists the sessions twice a second
/// while the phone shows the cockpit: parsing every saved conversation each time (tens of
/// megabytes) cost far more than the listing itself.
fn summaries_cache() -> &'static std::sync::Mutex<SummaryCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<SummaryCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn forget_summary(path: &Path) {
    summaries_cache().lock().unwrap_or_else(|e| e.into_inner()).remove(path);
}

/// Storage directory of the sessions.
pub struct SessionStore {
    root: PathBuf,
}

impl SessionStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Default location, in the user's data directory.
    pub fn default_location() -> Self {
        // `PO_SESSIONS_DIR` moves them (tests, a service tried on a copy of the sessions).
        if let Some(dir) = std::env::var_os("PO_SESSIONS_DIR").filter(|d| !d.is_empty()) {
            return Self::new(PathBuf::from(dir));
        }
        let root = dirs::data_dir()
            .map(|dir| dir.join("po").join("sessions"))
            .unwrap_or_else(|| PathBuf::from(".po/sessions"));
        Self::new(root)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Saves a session. The write is atomic: either the old version stays or the new one is
    /// complete, never a half-written file.
    pub fn save(&self, session: &SavedSession) -> Result<PathBuf, StoreError> {
        std::fs::create_dir_all(&self.root)?;
        let path = self.root.join(format!("{}.json", session.id));
        let temporary = path.with_extension("json.tmp");

        let json = serde_json::to_string_pretty(session)?;
        std::fs::write(&temporary, json)?;
        std::fs::rename(&temporary, &path)?;
        // Within one process, not even a write in the same tick of a coarse clock goes unseen.
        forget_summary(&path);
        Ok(path)
    }

    pub fn load(&self, id: &str) -> Result<SavedSession, StoreError> {
        Self::read(&self.root.join(format!("{id}.json")))
    }

    /// The whole session a summary stands for, read from the very file it was listed from.
    pub fn open(&self, summary: &SessionSummary) -> Result<SavedSession, StoreError> {
        Self::read(&summary.path)
    }

    fn read(path: &Path) -> Result<SavedSession, StoreError> {
        let text = std::fs::read_to_string(path).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                StoreError::NotFound
            } else {
                StoreError::Io(err)
            }
        })?;
        let saved: SavedSession = serde_json::from_str(&text)?;
        if saved.version > FORMAT_VERSION {
            return Err(StoreError::Incompatible {
                found: saved.version,
                expected: FORMAT_VERSION,
            });
        }
        Ok(saved)
    }

    /// Saved sessions, from newest to oldest.
    ///
    /// An unreadable file is skipped rather than fatal: a corrupted session must not prevent
    /// access to all the others.
    pub fn list(&self) -> Vec<SavedSession> {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut sessions: Vec<SavedSession> = entries
            .flatten()
            .filter(|entry| {
                entry.path().extension().is_some_and(|ext| ext == "json")
            })
            .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
            .filter_map(|text| serde_json::from_str::<SavedSession>(&text).ok())
            .filter(|saved| saved.version <= FORMAT_VERSION)
            .collect();

        sessions.sort_by(|a, b| b.saved_at.cmp(&a.saved_at).then(b.id.cmp(&a.id)));
        sessions
    }

    /// The saved sessions as a list shows them, from newest to oldest: the same sessions, in the
    /// same order, as [`Self::list`]. A file is parsed only when it changed since it was last
    /// read; otherwise listing costs one look at each file's time and size.
    pub fn summaries(&self) -> Vec<SessionSummary> {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let files: Vec<(PathBuf, Stamp)> = entries
            .flatten()
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
            .map(|entry| {
                let meta = entry.metadata().ok();
                (entry.path(), (meta.as_ref().and_then(|m| m.modified().ok()), meta.map_or(0, |m| m.len())))
            })
            .collect();
        let mut sessions = Vec::with_capacity(files.len());
        let mut cache = summaries_cache().lock().unwrap_or_else(|e| e.into_inner());
        for (path, stamp) in &files {
            // A file whose time cannot be read is always read again: its size alone says too little.
            let known = cache.get(path).filter(|(seen, _)| seen == stamp && stamp.0.is_some()).map(|(_, summary)| summary.clone());
            let summary = match known {
                Some(summary) => summary,
                None => {
                    // Read exactly as `list` reads it: what `list` skips is skipped here too.
                    let summary = std::fs::read_to_string(path)
                        .ok()
                        .and_then(|text| serde_json::from_str::<SavedSession>(&text).ok())
                        .filter(|saved| saved.version <= FORMAT_VERSION)
                        .map(|saved| SessionSummary::of(&saved, path));
                    cache.insert(path.clone(), (*stamp, summary.clone()));
                    summary
                }
            };
            sessions.extend(summary);
        }
        // A file gone from this folder leaves the cache with it.
        cache.retain(|path, _| path.parent() != Some(self.root.as_path()) || files.iter().any(|(p, _)| p == path));
        drop(cache);
        sessions.sort_by(|a, b| b.saved_at.cmp(&a.saved_at).then(b.id.cmp(&a.id)));
        sessions
    }

    /// The summaries of the sessions attached to a given working directory.
    pub fn summaries_for(&self, workspace: &Path) -> Vec<SessionSummary> {
        let target = workspace.display().to_string();
        self.summaries().into_iter().filter(|saved| same_folder(&saved.workspace, &target)).collect()
    }

    /// Sessions attached to a given working directory.
    pub fn list_for(&self, workspace: &Path) -> Vec<SavedSession> {
        let target = workspace.display().to_string();
        self.list().into_iter().filter(|saved| same_folder(&saved.workspace, &target)).collect()
    }

    /// The most recent session of the current directory - what `--continue` resumes. A session
    /// made by `po -p` is passed over: it is a script's, not the user's. Found among the
    /// summaries; only that one is then read in full.
    pub fn latest_for(&self, workspace: &Path) -> Option<SavedSession> {
        self.summaries_for(workspace).into_iter().filter(|saved| !saved.one_shot).find_map(|saved| self.open(&saved).ok())
    }

    pub fn delete(&self, id: &str) -> Result<(), StoreError> {
        let path = self.root.join(format!("{id}.json"));
        std::fs::remove_file(&path)?;
        forget_summary(&path);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use po_core::{ContentBlock, Pricing, Role, Usage};

    fn sample_session() -> Session {
        let mut session = Session::new("system instruction");
        session.push(Message::user("Refactor the rendering module"));
        session.push(Message::assistant("Okay, taking a look."));
        session.record(
            "opus",
            Usage { input_tokens: 100, output_tokens: 20, ..Default::default() },
            &Pricing { input_per_mtok: 15.0, output_per_mtok: 75.0, ..Default::default() },
            0.0,
        );
        session
    }

    #[test]
    fn a_branch_keeps_the_first_requests_and_their_answers_and_leaves_the_original() {
        let mut session = Session::new("system");
        session.push(Message::user("first"));
        session.push(Message::assistant("one"));
        session.push(Message::user("second"));
        session.push(Message { role: Role::Assistant, content: vec![ContentBlock::Text { text: "reading".into() }] });
        session.push(Message::tool_results(vec![ContentBlock::tool_result("t1", "file content")]));
        session.push(Message::assistant("two"));
        session.push(Message::user("third"));
        session.push(Message::assistant("three"));
        let saved = SavedSession::from_session(&session, Path::new("/project"), None);

        // Two requests kept: the tool results inside the second exchange do not count as one.
        let branch = saved.fork(2).unwrap();
        assert_ne!(branch.id, saved.id);
        assert_eq!(branch.messages.len(), 6);
        assert_eq!(branch.messages.last().unwrap().visible_text(), "two");
        assert!(branch.title.contains(&saved.title));
        assert_eq!(saved.messages.len(), 8, "the original is not touched");
        // Nothing kept: a blank conversation; more than there is: everything.
        assert!(saved.fork(0).unwrap().messages.is_empty());
        assert_eq!(saved.fork(9).unwrap().messages.len(), 8);

        // Requests compacted away are counted first; a cut among them is refused.
        let mut compacted = saved.clone();
        compacted.archive = vec![Message::user("old"), Message::assistant("old answer")];
        compacted.messages.insert(0, Message::user(format!("{} what happened", crate::session::SUMMARY_MARKER)));
        assert_eq!(compacted.fork(3).unwrap().messages.last().unwrap().visible_text(), "two");
        assert!(compacted.fork(0).is_none());
    }

    #[test]
    fn a_session_survives_a_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        let saved = SavedSession::from_session(&sample_session(), Path::new("/project"), Some("balanced"));

        store.save(&saved).unwrap();
        let reloaded = store.load(&saved.id).unwrap();

        assert_eq!(reloaded.messages.len(), 2);
        assert_eq!(reloaded.system, "system instruction");
        assert_eq!(reloaded.budget_mode.as_deref(), Some("balanced"));
        assert_eq!(reloaded.ledger.total_tokens(), 120);

        let session = reloaded.into_session();
        assert_eq!(session.messages[0].visible_text(), "Refactor the rendering module");
        assert!(session.ledger.total_cost() > 0.0, "the accounting must be restored");
    }

    #[test]
    fn the_task_goals_survive_a_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        let goals = vec![
            crate::goals::Goal { text: "tests pass".into(), check: "pytest".into(), passed: Some(true) },
            crate::goals::Goal { text: "no warnings".into(), check: "clippy".into(), passed: Some(false) },
        ];
        let saved = SavedSession::from_session(&sample_session(), Path::new("/project"), None).with_goals(goals.clone(), false);
        store.save(&saved).unwrap();
        let reloaded = store.load(&saved.id).unwrap();
        assert_eq!(reloaded.goals, goals, "the goals and their verdicts come back on resume");
        assert!(!reloaded.goals_verified);
    }

    #[test]
    fn what_the_server_reported_survives_a_restart() {
        // The gap between what Po counts and what the server read is what keeps a long session
        // from asking for room it does not have. Losing it at each restart would make every
        // session start blind again, and cut its replies exactly where the old one was cut.
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        let mut session = sample_session();
        session.note_prompt_size("qwen-local", 127_166, 106_373);
        let saved = SavedSession::from_session(&session, Path::new("/project"), None);

        store.save(&saved).unwrap();
        let reloaded = store.load(&saved.id).unwrap().into_session();

        assert_eq!(reloaded.prompt_overhead("qwen-local"), 127_166 - 106_373);
        assert_eq!(reloaded.base.as_ref().unwrap().model(), "qwen-local", "the markup is the model's own");
        // The very same correction applies before any new call: the request is sized as it was.
        assert_eq!(reloaded.request_tokens("qwen-local", 0), session.request_tokens("qwen-local", 0));

        // A session that never called a model has no base, and nothing is written for it.
        let plain = SavedSession::from_session(&sample_session(), Path::new("/project"), None);
        assert_eq!(plain.prompt_base, None);
        assert!(!serde_json::to_string(&plain).unwrap().contains("prompt_base"), "an empty field stays out of the file");
    }

    #[test]
    fn tool_calls_survive_persistence() {
        // This is the most fragile content: a lost identifier would break resumption.
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());

        let mut session = Session::new("sys");
        session.push(Message::user("read a.rs"));
        session.push(Message {
            role: Role::Assistant,
            content: vec![ContentBlock::ToolUse {
                id: "call_42".into(),
                name: "read".into(),
                input: serde_json::json!({"path": "a.rs"}),
            }],
        });
        session.push(Message::tool_results(vec![ContentBlock::tool_result("call_42", "content")]));

        let saved = SavedSession::from_session(&session, Path::new("/p"), None);
        store.save(&saved).unwrap();
        let reloaded = store.load(&saved.id).unwrap().into_session();

        let (id, name, _) = reloaded.messages[1].tool_uses().next().unwrap();
        assert_eq!(id, "call_42");
        assert_eq!(name, "read");
        match &reloaded.messages[2].content[0] {
            ContentBlock::ToolResult { tool_use_id, .. } => assert_eq!(tool_use_id, "call_42"),
            other => panic!("unexpected block: {other:?}"),
        }
    }

    #[test]
    fn the_title_comes_from_the_first_request() {
        let saved = SavedSession::from_session(&sample_session(), Path::new("/p"), None);
        assert_eq!(saved.title, "Refactor the rendering module");
        assert_eq!(saved.exchange_count(), 1);
    }

    #[test]
    fn a_long_title_is_cut_without_breaking_utf8() {
        let mut session = Session::new("");
        session.push(Message::user("é".repeat(200)));
        let saved = SavedSession::from_session(&session, Path::new("/p"), None);
        assert!(saved.title.chars().count() <= 61);
        assert!(saved.title.ends_with('…'));
    }

    #[test]
    fn a_session_without_a_request_has_a_fallback_title() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let saved = SavedSession::from_session(&Session::new(""), Path::new("/p"), None);
        assert_eq!(saved.title, "untitled session");
    }

    #[test]
    fn sessions_are_listed_from_newest_to_oldest() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());

        for index in 0..3 {
            let mut saved = SavedSession::from_session(&sample_session(), Path::new("/p"), None);
            saved.id = format!("id{index}");
            saved.saved_at = format!("2026-08-2{index}T10:00:00Z");
            store.save(&saved).unwrap();
        }
        let listed = store.list();
        assert_eq!(listed.len(), 3);
        assert_eq!(listed[0].id, "id2");
        assert_eq!(listed[2].id, "id0");
    }

    #[test]
    fn sessions_are_filtered_by_directory() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());

        let mut here = SavedSession::from_session(&sample_session(), Path::new("/project-a"), None);
        here.id = "a".into();
        let mut elsewhere = SavedSession::from_session(&sample_session(), Path::new("/project-b"), None);
        elsewhere.id = "b".into();
        store.save(&here).unwrap();
        store.save(&elsewhere).unwrap();

        let found = store.list_for(Path::new("/project-a"));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "a");
        assert_eq!(store.latest_for(Path::new("/project-a")).unwrap().id, "a");
        assert!(store.latest_for(Path::new("/unknown-project")).is_none());
        // A script's `po -p` session, more recent, is passed over.
        let mut report = SavedSession::from_session(&sample_session(), Path::new("/project-a"), None);
        report.id = "report".into();
        report.saved_at = "9999-01-01T00:00:00Z".into();
        report.one_shot = true;
        store.save(&report).unwrap();
        assert_eq!(store.latest_for(Path::new("/project-a")).unwrap().id, "a");
    }

    #[test]
    fn a_folder_typed_in_another_case_finds_its_sessions_on_windows() {
        assert!(same_folder(r"D:\Projets\Po", r"D:\Projets\Po\"));
        assert_eq!(same_folder(r"D:\Projets\Po", r"d:\projets\po"), cfg!(windows));
        assert!(!same_folder(r"D:\Projets\Po", r"D:\Projets\Pomme"));
    }

    #[test]
    fn a_corrupted_file_does_not_prevent_reading_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        let saved = SavedSession::from_session(&sample_session(), Path::new("/p"), None);
        store.save(&saved).unwrap();
        std::fs::write(dir.path().join("broken.json"), "{ this is not json").unwrap();

        assert_eq!(store.list().len(), 1, "the valid session must remain accessible");
    }

    #[test]
    fn the_summaries_list_what_the_full_list_lists_in_the_same_order() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        for (index, workspace) in ["/a", "/b", "/a"].into_iter().enumerate() {
            let mut session = sample_session();
            for _ in 0..index {
                session.push(Message::user("again"));
            }
            let mut saved = SavedSession::from_session(&session, Path::new(workspace), None);
            saved.id = format!("id{index}");
            saved.saved_at = "2026-08-20T10:00:00Z".into();
            store.save(&saved).unwrap();
        }
        let mut future = SavedSession::from_session(&sample_session(), Path::new("/a"), None);
        future.id = "future".into();
        future.version = FORMAT_VERSION + 1;
        store.save(&future).unwrap();
        std::fs::write(dir.path().join("broken.json"), "{ not json").unwrap();

        let full: Vec<_> = store.list().iter().map(|s| (s.id.clone(), s.title.clone(), s.exchange_count(), s.workspace.clone())).collect();
        let light: Vec<_> = store.summaries().iter().map(|s| (s.id.clone(), s.title.clone(), s.exchange_count(), s.workspace.clone())).collect();
        assert_eq!(light, full);
        assert_eq!(full.len(), 3, "the broken file and the future version stay out");
        let here: Vec<_> = store.summaries_for(Path::new("/a")).into_iter().map(|s| s.id).collect();
        assert_eq!(here, ["id2", "id0"], "same date: ordered by id, newest first");
        // A summary opens the very session it stands for.
        let first = &store.summaries()[0];
        assert_eq!(store.open(first).unwrap().messages.len(), 4);
    }

    #[test]
    fn a_listed_session_is_read_again_only_once_it_changed() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        let mut saved = SavedSession::from_session(&sample_session(), Path::new("/p"), None);
        saved.id = "s".into();
        let path = store.save(&saved).unwrap();
        assert_eq!(store.summaries()[0].exchange_count(), 1);

        // Rewritten by another process (no `save` here to forget it): seen at once.
        saved.messages.push(Message::user("one more"));
        saved.title = "changed elsewhere".into();
        std::fs::write(&path, serde_json::to_string_pretty(&saved).unwrap()).unwrap();
        let listed = store.summaries();
        assert_eq!((listed[0].title.as_str(), listed[0].exchange_count()), ("changed elsewhere", 2));

        // Same time and same size: the summary already read is reused, the file is not parsed.
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        let size = std::fs::metadata(&path).unwrap().len() as usize;
        std::fs::write(&path, " ".repeat(size)).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
        assert_eq!(store.summaries()[0].title, "changed elsewhere");

        // Saved through the store: forgotten at once, whatever the clock says.
        saved.title = "saved here".into();
        store.save(&saved).unwrap();
        assert_eq!(store.summaries()[0].title, "saved here");

        // Deleted: gone from the list, and a file come back under its name is read anew.
        store.delete("s").unwrap();
        assert!(store.summaries().is_empty());
        std::fs::write(&path, "{ not json").unwrap();
        assert!(store.summaries().is_empty());
        std::fs::write(&path, serde_json::to_string(&saved).unwrap()).unwrap();
        assert_eq!(store.summaries().len(), 1, "a broken file that was repaired is listed again");
    }

    #[test]
    fn a_future_version_is_explicitly_refused() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        let mut saved = SavedSession::from_session(&sample_session(), Path::new("/p"), None);
        saved.version = FORMAT_VERSION + 1;
        store.save(&saved).unwrap();

        // Better to refuse clearly than to misread a newer session.
        assert!(matches!(store.load(&saved.id), Err(StoreError::Incompatible { .. })));
        assert!(store.list().is_empty());
    }

    #[test]
    fn a_missing_session_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        assert!(matches!(store.load("nonexistent"), Err(StoreError::NotFound)));
    }

    #[test]
    fn writing_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        let saved = SavedSession::from_session(&sample_session(), Path::new("/p"), None);
        store.save(&saved).unwrap();

        let temporaries = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|entry| entry.path().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(temporaries, 0);
    }

    #[test]
    fn a_session_can_be_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        let saved = SavedSession::from_session(&sample_session(), Path::new("/p"), None);
        store.save(&saved).unwrap();
        store.delete(&saved.id).unwrap();
        assert!(store.list().is_empty());
    }

    #[test]
    fn the_timestamp_is_a_plausible_iso_date() {
        let stamp = timestamp();
        assert!(stamp.ends_with('Z'));
        assert_eq!(stamp.len(), 20);
        // The date must be later than the writing of this test.
        assert!(stamp.starts_with("202") || stamp.starts_with("203"));
    }

    #[test]
    fn date_conversion_is_correct() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        // Leap year: February 29 must exist.
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
    }

    #[test]
    fn two_sessions_created_back_to_back_have_distinct_identifiers() {
        let a = SavedSession::from_session(&sample_session(), Path::new("/p"), None);
        std::thread::sleep(std::time::Duration::from_millis(2));
        let b = SavedSession::from_session(&sample_session(), Path::new("/p"), None);
        assert_ne!(a.id, b.id);
    }

    #[test]
    fn settings_travel_with_the_session_and_old_ones_stay_readable() {
        let mut session = Session::new("sys");
        session.push(po_core::Message::user("hello"));
        let settings = crate::SessionSettings {
            reasoning_effort: Some("low".into()),
            temperature: Some(0.2),
            criteria: vec!["compile".into()],
            show_thinking: true,
            thinking_budget: Some(4096),
            work_mode: Some("bypass".into()),
            model: Some("qwen".into()),
            last_model: Some("qwen".into()),
            ..Default::default()
        };
        let saved = SavedSession::from_session(&session, Path::new("/tmp"), None).with_settings(settings.clone());
        let text = serde_json::to_string(&saved).unwrap();
        let reread: SavedSession = serde_json::from_str(&text).unwrap();
        assert_eq!(reread.settings, settings);

        // A session saved before settings existed is read back without error.
        let mut old: serde_json::Value = serde_json::from_str(&text).unwrap();
        old.as_object_mut().unwrap().remove("settings");
        let reread: SavedSession = serde_json::from_value(old).unwrap();
        assert_eq!(reread.settings, crate::SessionSettings::default());
    }
}
