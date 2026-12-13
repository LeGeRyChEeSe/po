//! Po Labs on the interface side: the notebook of requests about Po, and the shortcuts.
//!
//! During a session, the model writes down what the user says about Po itself - a display
//! issue, a bug, an idea - without acting on it: the notebook. When Po is idle, a discreet
//! proposal offers to have Po Labs implement it, in a session of its own. The notebook is a
//! file, so that a request outlives the session it was made in, and it stays in English: it
//! feeds the public repository's issues.
//!
//! Po Labs works like a pupil with homework in several subjects: one change at a time is on
//! trial - built, installed, and in the user's hands - and the next request waits until the user
//! has said whether to keep it, undo it or have it adjusted. Meanwhile, everything the user says
//! about Po is sorted: a remark on the change on trial, an update of a request already noted, or
//! a new one.
//!
//! Po Labs is one for every Po open on the machine: the notebook, the change on trial and the Po
//! Labs session are files that every session reads (again every second) and changes under a lock.
//! One session at a time holds Po Labs - the one where it was opened - and the others show it
//! greyed, without proposal, question or card opening by itself; what they hear about Po still
//! goes into the notebook.

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    Pending,
    /// Put on hold by the user: Po Labs leaves it until it is taken off hold.
    Held,
    /// Implemented, and on trial: the user has not said yet whether to keep it.
    Trial,
    /// Implemented and built, its test put off by the user: the change is out of the workspace and
    /// its build is kept, to be tried and taken up later ([`Notebook::parked`]).
    Later,
    /// Implemented and kept by the user.
    Done,
    /// Withdrawn by the user.
    Dropped,
    /// Implemented, tried, and undone by the user.
    Refused,
}

/// When the user can see a change at work, so that they are asked about it only then: at once
/// (a text on screen), after their next turn, or once tools were called (how calls look).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Visible {
    AtOnce,
    #[default]
    NextTurn,
    ToolCalls,
}

impl Visible {
    pub fn parse(raw: &str) -> Self {
        match raw {
            "at_once" => Self::AtOnce,
            "tool_calls" => Self::ToolCalls,
            _ => Self::NextTurn,
        }
    }
}

/// The change on trial: built, installed, committed in the Po Labs workspace between `base` and
/// `head`, waiting for the user's verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trial {
    /// The requests it implements.
    pub ids: Vec<u32>,
    pub summary: String,
    /// The workspace's commit before it, and its own last one.
    pub base: String,
    pub head: String,
    #[serde(default)]
    pub visible: Visible,
    /// The binary it replaced: undoing the change puts it back without a build.
    #[serde(default)]
    pub previous: Option<String>,
    #[serde(default)]
    pub date: String,
    /// What the user wants adjusted, not yet taken up by Po Labs.
    #[serde(default)]
    pub revisions: Vec<String>,
    /// The `head` the user's session was told about.
    #[serde(default)]
    pub announced: String,
    /// The code of this contribution is being changed: Po runs its version, and `base` is the
    /// contribution as it was.
    #[serde(default)]
    pub contribution: Option<u32>,
    /// Then, the latest version, to go back to afterwards.
    #[serde(default)]
    pub tip: String,
    /// The build of the change, set apart: tried in a window of its own (`Test`), installed only
    /// once kept. Without it (an older trial), the change was installed at once.
    #[serde(default)]
    pub binary: Option<String>,
    /// How to try it, written by Po Labs: what Po checks itself, what only the user can judge.
    #[serde(default)]
    pub test_plan: String,
}

impl Trial {
    /// The code of a contribution is being changed, and Po Labs has not changed it yet.
    pub fn untouched(&self) -> bool {
        self.contribution.is_some() && self.head == self.base
    }
}

/// A change kept by the user: the material of a contribution, which Po Labs writes, and the
/// user reviews before it is shared with Po's community.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub ids: Vec<u32>,
    pub summary: String,
    pub base: String,
    pub head: String,
    /// It touches Po's core (agent, models, tools, sessions), rather than extending it: what the
    /// model said, overruled by fixed rules on the files changed.
    #[serde(default)]
    pub core: bool,
    #[serde(default)]
    pub date: String,
    /// Its number among the contributions.
    #[serde(default)]
    pub id: u32,
    /// The text of the contribution, once written.
    #[serde(default)]
    pub draft: Option<Draft>,
    #[serde(default)]
    pub share: Share,
    #[serde(default)]
    pub files: Vec<String>,
}

/// The text of a contribution: for the maintainers in English, and for the user in their
/// language, without jargon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Draft {
    pub title: String,
    pub description: String,
    /// Where it goes in the community catalog: appearance, commands, tools, models…
    pub category: String,
    /// What it changes, in two or three plain sentences in the user's language.
    pub user_summary: String,
}

/// What it takes to write a contribution: the model call, the files changed, and whether those
/// make it core whatever the model says.
#[derive(Debug, Clone)]
pub struct ContributionJob {
    pub system: String,
    pub prompt: String,
    pub files: Vec<String>,
    pub core_by_rule: bool,
}

/// The model's answer: the text, and whether it judged the change core. Tolerates text around
/// the JSON object.
pub fn parse_draft(reply: &str) -> Option<(Draft, bool)> {
    let start = reply.find('{')?;
    let end = reply.rfind('}')?;
    let value: serde_json::Value = serde_json::from_str(reply.get(start..=end)?).ok()?;
    let text = |key: &str| value[key].as_str().unwrap_or("").trim().to_owned();
    let draft = Draft { title: text("title"), description: text("description"), category: text("category"), user_summary: text("user_summary") };
    (!draft.title.is_empty()).then(|| (draft, value["core"].as_bool().unwrap_or(false)))
}

/// Where a contribution stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Share {
    /// Written, or being written, and not reviewed yet.
    #[default]
    Ready,
    /// Set aside by the user: in `/contributions`, to decide later.
    Aside,
    /// Sent to Po's repository, at this address.
    Shared(String),
    /// Deleted by the user (the change stays in their Po).
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub id: u32,
    pub summary: String,
    /// bug, improvement, idea.
    #[serde(default)]
    pub kind: String,
    /// Touches Po's core behavior rather than its appearance.
    #[serde(default)]
    pub core: bool,
    #[serde(default)]
    pub status: Status,
    #[serde(default)]
    pub date: String,
    /// The Po Labs sessions that worked on it, oldest first: its history, to read again.
    #[serde(default)]
    pub sessions: Vec<String>,
}

impl Item {
    /// Still to be done: waiting in line, or on hold.
    pub fn open(&self) -> bool {
        matches!(self.status, Status::Pending | Status::Held)
    }

    /// The request as the model reads it.
    pub fn line(&self) -> String {
        format!("#{} [{}{}] {}", self.id, if self.kind.is_empty() { "idea" } else { &self.kind }, if self.core { ", core" } else { "" }, self.summary)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Notebook {
    /// The requests, in the order the user wants them done.
    #[serde(default)]
    pub items: Vec<Item>,
    /// Bumped at every change: a proposal set aside reappears only when the notebook changed.
    #[serde(default)]
    pub revision: u64,
    /// The Po Labs session implementing the notebook, until it is done: reopened where it was
    /// left, even after a restart.
    #[serde(default)]
    pub session: Option<String>,
    /// The change on trial, if any.
    #[serde(default)]
    pub trial: Option<Trial>,
    /// The changes kept, oldest first.
    #[serde(default)]
    pub kept: Vec<Kept>,
    /// The changes whose test the user put off, oldest first: built, out of the workspace.
    #[serde(default)]
    pub parked: Vec<Trial>,
    /// What sessions asked of Po Labs' host (a verdict, launch, pause...), oldest first: it takes
    /// them at its next look, every second or two.
    #[serde(default)]
    pub asked: Vec<Asked>,
}

/// An action on Po Labs asked by a session, for the host that runs Po Labs on its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    pub action: String,
    #[serde(default)]
    pub id: Option<u32>,
    #[serde(default)]
    pub text: Option<String>,
}

/// The lease's session name of Po Labs' own host (started by Po's service): no session takes
/// Po Labs from it, it runs whatever session is open or not.
pub const HOST_SESSION: &str = "labs-host";

/// Po Labs runs in its host now (its lease is alive).
pub fn host_running() -> bool {
    lease().is_some_and(|l| l.session == HOST_SESSION)
}

/// This Po is the window where a change of Po Labs is tried: Po Labs itself stays off in it.
pub fn test_session() -> bool {
    std::env::var_os(TEST_MARK).is_some()
}

/// Set in the environment of a test window: the `head` of the change tried there.
pub const TEST_MARK: &str = "PO_LABS_TEST";
/// The file holding what a test window's model is told (the change, how to try it), written by
/// the Po that opens it: a trial's build, older than the notebook, may not read the notebook.
pub const TEST_BRIEF: &str = "PO_LABS_TEST_BRIEF";

/// Where the builds of the changes on trial are set apart, each in a folder of its own.
pub fn trials_dir() -> Option<PathBuf> {
    Some(labs_dir()?.join("trials"))
}

/// The folder of Po Labs' files, shared by every Po open.
fn labs_dir() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("po").join("labs"))
}

fn notebook_path() -> Option<PathBuf> {
    Some(labs_dir()?.join("notebook.json"))
}

/// Runs `f` while holding the lock of Po Labs' files: another Po changing them waits.
fn locked<R>(f: impl FnOnce() -> std::io::Result<R>) -> std::io::Result<R> {
    let dir = labs_dir().ok_or_else(|| std::io::Error::other("configuration directory not found"))?;
    std::fs::create_dir_all(&dir)?;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(".lock"))?;
    lock.lock()?;
    let result = f();
    let _ = lock.unlock();
    result
}

/// Writes a file whole or not at all: a Po reading it at the same time never sees half of it.
fn write_atomic(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    let temp = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}

impl Notebook {
    pub fn load() -> Self {
        notebook_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Asks the host something (see [`Asked`]).
    pub fn ask(&mut self, action: &str, id: Option<u32>, text: Option<&str>) {
        self.asked.push(Asked { action: action.to_owned(), id, text: text.map(str::to_owned) });
        self.revision += 1;
    }

    /// The host takes what was asked.
    pub fn take_asked(&mut self) -> Vec<Asked> {
        if !self.asked.is_empty() {
            self.revision += 1;
        }
        std::mem::take(&mut self.asked)
    }

    fn save(&self) -> std::io::Result<()> {
        let path = notebook_path().ok_or_else(|| std::io::Error::other("configuration directory not found"))?;
        write_atomic(&path, &serde_json::to_string_pretty(self).unwrap_or_default())
    }

    /// Changes the notebook as it is on disk now, under the lock: two Po changing it at once
    /// each keep the other's change. Returns the notebook as saved, and what `f` returned.
    pub fn modify<R>(f: impl FnOnce(&mut Notebook) -> R) -> std::io::Result<(Notebook, R)> {
        locked(|| {
            let mut book = Notebook::load();
            let result = f(&mut book);
            book.save()?;
            Ok((book, result))
        })
    }

    pub fn pending(&self) -> Vec<&Item> {
        self.items.iter().filter(|i| i.status == Status::Pending).collect()
    }

    pub fn add(&mut self, summary: &str, kind: &str, core: bool) -> u32 {
        let id = self.items.iter().map(|i| i.id).max().unwrap_or(0) + 1;
        self.items.push(Item {
            id,
            summary: summary.trim().to_owned(),
            kind: kind.to_owned(),
            core,
            status: Status::Pending,
            date: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
            sessions: Vec::new(),
        });
        self.revision += 1;
        id
    }

    /// The request Po Labs works on: the one on trial, else the first one waiting in the user's
    /// order. Po Labs implements the requests one by one, each in a session of its own.
    pub fn current(&self) -> Option<&Item> {
        if let Some(trial) = &self.trial {
            return trial.ids.iter().find_map(|id| self.items.iter().find(|i| i.id == *id));
        }
        self.pending().into_iter().next()
    }

    /// Moves the open request `id` to place `to` among the open requests (0 = next to be done);
    /// false when there is no such request.
    pub fn move_item(&mut self, id: u32, to: usize) -> bool {
        let Some(from) = self.items.iter().position(|i| i.id == id && i.open()) else { return false };
        let item = self.items.remove(from);
        let open: Vec<usize> = self.items.iter().enumerate().filter(|(_, i)| i.open()).map(|(n, _)| n).collect();
        let at = match open.get(to) {
            Some(&at) => at,
            None => open.last().map_or(self.items.len(), |last| last + 1),
        };
        self.items.insert(at, item);
        self.revision += 1;
        true
    }

    /// The user wants request `id` done next: first in line, and off hold.
    pub fn prioritize(&mut self, id: u32) -> bool {
        let Some(item) = self.items.iter_mut().find(|i| i.id == id && i.open()) else { return false };
        item.status = Status::Pending;
        self.move_item(id, 0)
    }

    /// The user rewrites an open request (its words, nothing else).
    pub fn edit(&mut self, id: u32, summary: &str) -> bool {
        let summary = summary.trim();
        let Some(item) = self.items.iter_mut().find(|i| i.id == id && i.open()) else { return false };
        if summary.is_empty() {
            return false;
        }
        item.summary = summary.to_owned();
        self.revision += 1;
        true
    }

    /// Puts the open request `id` on hold (Po Labs leaves it), or back in line.
    pub fn hold(&mut self, id: u32, on: bool) -> bool {
        let Some(item) = self.items.iter_mut().find(|i| i.id == id && i.open()) else { return false };
        item.status = if on { Status::Held } else { Status::Pending };
        self.revision += 1;
        true
    }

    /// Po Labs opened session `key` for the request it works on: kept with the request, so that
    /// its work can be read again, live or once done.
    pub fn attach_session(&mut self, key: &str) {
        self.session = Some(key.to_owned());
        let current = self.current().map(|i| i.id);
        if let Some(item) = current.and_then(|id| self.items.iter_mut().find(|i| i.id == id))
            && !item.sessions.iter().any(|s| s == key)
        {
            item.sessions.push(key.to_owned());
        }
        self.revision += 1;
    }

    /// The user puts off the test of the change on trial: it leaves the line - its requests
    /// marked "later", its build kept - and Po Labs goes on with the next request. Only a change
    /// built apart can wait (an older one was installed at once). The host takes the change out of
    /// the workspace.
    pub fn park_trial(&mut self) -> Option<Trial> {
        let trial = self.trial.take_if(|t| t.contribution.is_none() && t.binary.is_some())?;
        for item in self.items.iter_mut().filter(|i| trial.ids.contains(&i.id)) {
            item.status = Status::Later;
        }
        self.parked.push(trial.clone());
        self.session = None;
        self.revision += 1;
        Some(trial)
    }

    /// The change put off whose last commit is `head` (or starts with it, from 7 characters).
    pub fn parked(&self, head: &str) -> Option<&Trial> {
        self.parked_index(head).map(|at| &self.parked[at])
    }

    fn parked_index(&self, head: &str) -> Option<usize> {
        let head = head.trim();
        if head.len() < 7 {
            return None;
        }
        self.parked.iter().position(|t| t.head == head || t.head.starts_with(head))
    }

    /// A change put off comes back on trial, where it now stands in the workspace (`base` to
    /// `new_head`, built as `binary`); false when another change is on trial or it is not parked.
    pub fn unpark(&mut self, head: &str, base: &str, new_head: &str, binary: Option<String>) -> bool {
        if self.trial.is_some() {
            return false;
        }
        let Some(at) = self.parked_index(head) else { return false };
        let mut trial = self.parked.remove(at);
        trial.base = base.to_owned();
        trial.head = new_head.to_owned();
        trial.binary = binary;
        trial.announced = String::new();
        trial.revisions.clear();
        for item in self.items.iter_mut().filter(|i| trial.ids.contains(&i.id)) {
            item.status = Status::Trial;
        }
        self.trial = Some(trial);
        self.revision += 1;
        true
    }

    /// A change put off is thrown away: its requests are marked refused.
    pub fn drop_parked(&mut self, head: &str) -> Option<Trial> {
        let at = self.parked_index(head)?;
        let trial = self.parked.remove(at);
        for item in self.items.iter_mut().filter(|i| trial.ids.contains(&i.id)) {
            item.status = Status::Refused;
        }
        self.revision += 1;
        Some(trial)
    }

    /// Rewrites a pending request; false if there is none with this id.
    pub fn update(&mut self, id: u32, summary: Option<&str>, kind: Option<&str>, core: Option<bool>) -> bool {
        let Some(item) = self.items.iter_mut().find(|i| i.id == id && i.status == Status::Pending) else {
            return false;
        };
        if let Some(summary) = summary.filter(|s| !s.trim().is_empty()) {
            item.summary = summary.trim().to_owned();
        }
        if let Some(kind) = kind {
            item.kind = kind.to_owned();
        }
        if let Some(core) = core {
            item.core = core;
        }
        self.revision += 1;
        true
    }

    pub fn set_status(&mut self, id: u32, status: Status) -> bool {
        let Some(item) = self.items.iter_mut().find(|i| i.id == id) else { return false };
        item.status = status;
        self.revision += 1;
        true
    }

    /// Po Labs applied a change: it goes on trial, for the requests `ids` (the first pending one
    /// when none is named). Applied again while on trial (adjusted), the same trial goes on, with
    /// its new head, and the user is asked again.
    pub fn start_trial(&mut self, ids: &[u32], summary: &str, base: &str, head: &str, visible: Visible, previous: Option<String>) {
        let mut ids: Vec<u32> = ids.iter().copied().filter(|id| self.items.iter().any(|i| i.id == *id)).collect();
        if let Some(trial) = &self.trial {
            ids.extend(trial.ids.iter().copied());
        }
        if ids.is_empty() {
            ids.extend(self.current().map(|i| i.id));
        }
        ids.sort_unstable();
        ids.dedup();
        // The requests of a contribution being changed stay done.
        if self.trial.as_ref().is_none_or(|t| t.contribution.is_none()) {
            for item in self.items.iter_mut().filter(|i| ids.contains(&i.id)) {
                item.status = Status::Trial;
            }
        }
        let date = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
        self.trial = Some(match self.trial.take() {
            Some(trial) => Trial {
                ids,
                summary: summary.trim().to_owned(),
                head: head.to_owned(),
                visible,
                date,
                revisions: Vec::new(),
                previous: trial.previous.clone().or(previous),
                ..trial
            },
            None => Trial {
                ids,
                summary: summary.trim().to_owned(),
                base: base.to_owned(),
                head: head.to_owned(),
                visible,
                previous,
                date,
                revisions: Vec::new(),
                announced: String::new(),
                contribution: None,
                tip: String::new(),
                binary: None,
                test_plan: String::new(),
            },
        });
        self.revision += 1;
    }

    /// The user changes the code of contribution `id`: Po runs its version (switched from `tip`,
    /// installed over `previous`), and what they say about Po adjusts it, as for a change on trial.
    pub fn reopen(&mut self, id: u32, tip: &str, previous: Option<String>) -> bool {
        let Some(kept) = self.kept.iter().find(|k| k.id == id).cloned() else { return false };
        self.trial = Some(Trial {
            ids: kept.ids,
            summary: kept.draft.as_ref().map(|d| d.title.clone()).unwrap_or(kept.summary),
            base: kept.head.clone(),
            head: kept.head,
            visible: Visible::NextTurn,
            previous,
            date: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
            revisions: Vec::new(),
            announced: String::new(),
            contribution: Some(id),
            tip: tip.to_owned(),
            binary: None,
            test_plan: String::new(),
        });
        self.session = None;
        self.revision += 1;
        true
    }

    /// The change of a contribution's code is over: kept (its contribution is written again from
    /// the new code) or undone; the contributions after it were replayed on top (`rebased`: their
    /// new base and head). Returns the contribution's number.
    pub fn finish_contribution(&mut self, keep: bool, rebased: &[(u32, String, String)]) -> Option<u32> {
        let trial = self.trial.take_if(|t| t.contribution.is_some())?;
        let id = trial.contribution?;
        if keep && let Some(kept) = self.kept.iter_mut().find(|k| k.id == id).filter(|_| trial.head != trial.base) {
            kept.head = trial.head;
            kept.draft = None;
            kept.share = Share::Ready;
            kept.files.clear();
        }
        for (other, base, head) in rebased {
            if let Some(kept) = self.kept.iter_mut().find(|k| k.id == *other) {
                kept.base = base.clone();
                kept.head = head.clone();
            }
        }
        self.session = None;
        self.revision += 1;
        Some(id)
    }

    /// The user keeps the change on trial: its requests are done, and it waits to be shared.
    pub fn keep_trial(&mut self) -> Option<Kept> {
        let trial = self.trial.take_if(|t| t.contribution.is_none())?;
        let mut core = false;
        for item in self.items.iter_mut().filter(|i| trial.ids.contains(&i.id)) {
            item.status = Status::Done;
            core |= item.core;
        }
        let id = self.kept.iter().map(|k| k.id).max().unwrap_or(0) + 1;
        let kept = Kept {
            ids: trial.ids,
            summary: trial.summary,
            base: trial.base,
            head: trial.head,
            core,
            date: trial.date,
            id,
            draft: None,
            share: Share::Ready,
            files: Vec::new(),
        };
        self.kept.push(kept.clone());
        // The next request starts a fresh session.
        self.session = None;
        self.revision += 1;
        Some(kept)
    }

    /// The user undoes the change on trial: its requests are marked refused.
    pub fn refuse_trial(&mut self) -> Option<Trial> {
        let trial = self.trial.take_if(|t| t.contribution.is_none())?;
        for item in self.items.iter_mut().filter(|i| trial.ids.contains(&i.id)) {
            item.status = Status::Refused;
        }
        self.session = None;
        self.revision += 1;
        Some(trial)
    }

    /// A remark of the user on the change on trial, for Po Labs to take up; false if none is.
    pub fn revise(&mut self, remark: &str) -> bool {
        let Some(trial) = self.trial.as_mut() else { return false };
        trial.revisions.push(remark.trim().to_owned());
        self.revision += 1;
        true
    }

    /// A change on trial waits for the user's verdict (nothing left to adjust).
    pub fn awaiting_verdict(&self) -> bool {
        self.trial.as_ref().is_some_and(|t| t.revisions.is_empty())
    }

    /// Po Labs has something to do: adjust the change on trial, or else, with none on trial, take
    /// the next request. A change waiting for the verdict holds the rest back.
    pub fn has_work(&self) -> bool {
        match &self.trial {
            Some(trial) => !trial.revisions.is_empty(),
            None => self.undrafted().is_some() || !self.pending().is_empty(),
        }
    }

    /// A kept change whose contribution is not written yet: written before the next request.
    pub fn undrafted(&self) -> Option<&Kept> {
        self.kept.iter().find(|k| k.share == Share::Ready && k.draft.is_none())
    }

    /// Writes the text of contribution `id`; `core` is the final verdict on its nature.
    pub fn set_draft(&mut self, id: u32, draft: Draft, core: bool, files: Vec<String>) -> bool {
        let Some(kept) = self.kept.iter_mut().find(|k| k.id == id) else { return false };
        kept.draft = Some(draft);
        kept.core = core;
        if !files.is_empty() {
            kept.files = files;
        }
        self.revision += 1;
        true
    }

    /// Contributions written and waiting for the user's review.
    pub fn to_review(&self) -> Vec<&Kept> {
        self.kept.iter().filter(|k| k.share == Share::Ready && k.draft.is_some()).collect()
    }

    /// Contributions the user set aside.
    pub fn aside(&self) -> Vec<&Kept> {
        self.kept.iter().filter(|k| k.share == Share::Aside && k.draft.is_some()).collect()
    }

    /// Everything in the notebook is done - no change on trial, no request, every contribution
    /// written - and contributions wait for the review: time to offer it.
    pub fn review_ready(&self) -> bool {
        self.trial.is_none() && self.pending().is_empty() && self.undrafted().is_none() && !self.to_review().is_empty()
    }

    pub fn set_share(&mut self, id: u32, share: Share) -> bool {
        let Some(kept) = self.kept.iter_mut().find(|k| k.id == id) else { return false };
        kept.share = share;
        self.revision += 1;
        true
    }

    /// The change on trial, as the models read it.
    pub fn trial_text(&self) -> String {
        match &self.trial {
            None => "(no change on trial)".into(),
            Some(trial) => {
                let ids: Vec<String> = trial.ids.iter().map(|id| format!("#{id}")).collect();
                let mut text = format!("{} {}", ids.join(", "), trial.summary);
                for remark in &trial.revisions {
                    text.push_str(&format!("\n  - to adjust: {remark}"));
                }
                text
            }
        }
    }

    /// The pending requests as the model reads them.
    pub fn pending_text(&self) -> String {
        let pending = self.pending();
        if pending.is_empty() {
            return "(no pending request)".into();
        }
        pending.iter().map(|i| i.line()).collect::<Vec<_>>().join("\n")
    }

    /// The request Po Labs works on, as the model reads it.
    pub fn current_text(&self) -> String {
        self.current().map_or_else(|| "(no pending request)".into(), Item::line)
    }
}

/// Which session holds Po Labs: renewed every few seconds by that session, so that a Po closed
/// or killed lets it go by itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lease {
    /// The user's session holding it (it keeps it across a restart).
    pub session: String,
    pub pid: u32,
    /// Its project's folder name, to say where Po Labs is.
    pub project: String,
    /// Last renewal, in seconds since 1970.
    pub beat: i64,
    /// Po Labs is at work there: it cannot be taken from it.
    pub working: bool,
    /// What it is doing, for the greyed card of the other sessions.
    #[serde(default)]
    pub activity: String,
}

/// A lease not renewed for this long is free.
const LEASE_SECONDS: i64 = 20;

fn lease_path() -> Option<PathBuf> {
    Some(labs_dir()?.join("owner.json"))
}

fn now() -> i64 {
    chrono::Local::now().timestamp()
}

fn read_lease() -> Option<Lease> {
    let lease: Lease = serde_json::from_str(&std::fs::read_to_string(lease_path()?).ok()?).ok()?;
    (now() - lease.beat < LEASE_SECONDS).then_some(lease)
}

/// The session holding Po Labs now, if any.
pub fn lease() -> Option<Lease> {
    read_lease()
}

/// Takes or renews Po Labs for `session`: granted when nobody holds it, when `session` already
/// does, or with `force` when its holder is not at work. Returns the lease in place afterwards.
pub fn claim(session: &str, project: &str, working: bool, activity: &str, force: bool) -> std::io::Result<Lease> {
    locked(|| {
        // Po Labs' host keeps it: a session never takes it, even forced.
        if let Some(held) = read_lease().filter(|l| l.session != session && (!force || l.working || l.session == HOST_SESSION)) {
            return Ok(held);
        }
        let lease = Lease {
            session: session.to_owned(),
            pid: std::process::id(),
            project: project.to_owned(),
            beat: now(),
            working,
            activity: activity.to_owned(),
        };
        let path = lease_path().ok_or_else(|| std::io::Error::other("configuration directory not found"))?;
        write_atomic(&path, &serde_json::to_string(&lease).unwrap_or_default())?;
        Ok(lease)
    })
}

/// This Po restarts on session `session`: the lease it holds goes with it, whatever key it had
/// (a session never saved before has none of its own yet).
pub fn hand_over(session: &str) {
    let _ = locked(|| {
        if let Some(mut lease) = read_lease().filter(|l| l.pid == std::process::id())
            && let Some(path) = lease_path()
        {
            lease.session = session.to_owned();
            lease.beat = now();
            write_atomic(&path, &serde_json::to_string(&lease).unwrap_or_default())?;
        }
        Ok(())
    });
}

/// Lets Po Labs go, if `session` holds it.
pub fn release(session: &str) {
    let _ = locked(|| {
        if read_lease().is_some_and(|l| l.session == session)
            && let Some(path) = lease_path()
        {
            let _ = std::fs::remove_file(path);
        }
        Ok(())
    });
}

/// Po Labs installed another Po (a change applied or undone): every Po open reads it, to
/// restart on it once idle.
pub fn mark_installed(what: &str) {
    if let Some(path) = labs_dir().map(|d| d.join("installed.txt")) {
        let _ = locked(|| write_atomic(&path, &format!("{} {what}\n", now())));
    }
}

/// The last install announced by [`mark_installed`].
pub fn installed_mark() -> String {
    labs_dir().and_then(|d| std::fs::read_to_string(d.join("installed.txt")).ok()).unwrap_or_default()
}

/// What the user says about the change on trial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Test,
    Keep,
    Undo,
    Revise,
    /// Tried later: the change waits aside, built, and Po Labs goes on with the next request.
    Later,
}

impl Verdict {
    pub const ALL: [Verdict; 5] = [Verdict::Test, Verdict::Keep, Verdict::Undo, Verdict::Revise, Verdict::Later];

    /// Its key on the card, in the interface language (o/n/m in French, y/n/e in English): a
    /// plain letter, only taken while the card is open and the input empty.
    pub fn key(self) -> char {
        let key = match self {
            Verdict::Test => po_i18n::t!("tui.labs.key_test"),
            Verdict::Keep => po_i18n::t!("tui.labs.key_keep"),
            Verdict::Undo => po_i18n::t!("tui.labs.key_undo"),
            Verdict::Revise => po_i18n::t!("tui.labs.key_revise"),
            Verdict::Later => po_i18n::t!("tui.labs.key_park"),
        };
        key.chars().next().unwrap_or('?')
    }

    pub fn from_key(c: char) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.key() == c.to_ascii_lowercase())
    }

    pub fn label(self) -> &'static str {
        match self {
            Verdict::Test => po_i18n::t!("tui.labs.test"),
            Verdict::Keep => po_i18n::t!("tui.labs.keep"),
            Verdict::Undo => po_i18n::t!("tui.labs.undo"),
            Verdict::Revise => po_i18n::t!("tui.labs.revise"),
            Verdict::Later => po_i18n::t!("tui.labs.later"),
        }
    }
}

/// The name of a category of contributions and of the catalog, in the interface's language.
pub fn category_label(category: &str) -> String {
    match category {
        "appearance" => po_i18n::t!("tui.labs.cat.appearance").to_owned(),
        "commands" => po_i18n::t!("tui.labs.cat.commands").to_owned(),
        "tools" => po_i18n::t!("tui.labs.cat.tools").to_owned(),
        "models" => po_i18n::t!("tui.labs.cat.models").to_owned(),
        "sessions" => po_i18n::t!("tui.labs.cat.sessions").to_owned(),
        "performance" => po_i18n::t!("tui.labs.cat.performance").to_owned(),
        "accessibility" => po_i18n::t!("tui.labs.cat.accessibility").to_owned(),
        "other" | "" => po_i18n::t!("tui.labs.cat.other").to_owned(),
        other => other.to_owned(),
    }
}

/// What the user does with a contribution on review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContribAction {
    Share,
    Later,
    Delete,
    Edit,
    /// Then: its text only, or its code (Po switches to its version).
    EditText,
    EditCode,
    /// Share asks first: sent, or not.
    Send,
    Back,
}

impl ContribAction {
    pub const ALL: [ContribAction; 4] = [ContribAction::Share, ContribAction::Later, ContribAction::Delete, ContribAction::Edit];
    /// The choice offered by Edit.
    pub const EDIT: [ContribAction; 2] = [ContribAction::EditText, ContribAction::EditCode];
    /// The question asked by Share.
    pub const CONFIRM: [ContribAction; 2] = [ContribAction::Send, ContribAction::Back];

    /// Its key on the review card, in the interface language (p/g/s/m in French, s/l/d/e in
    /// English): only taken while the card is open and the input empty.
    pub fn key(self) -> char {
        let key = match self {
            ContribAction::Share => po_i18n::t!("tui.labs.key_share"),
            ContribAction::Later => po_i18n::t!("tui.labs.key_later"),
            ContribAction::Delete => po_i18n::t!("tui.labs.key_delete"),
            ContribAction::Edit => po_i18n::t!("tui.labs.key_edit"),
            ContribAction::EditText => po_i18n::t!("tui.labs.key_edit_text"),
            ContribAction::EditCode => po_i18n::t!("tui.labs.key_edit_code"),
            ContribAction::Send => po_i18n::t!("tui.labs.key_send"),
            ContribAction::Back => po_i18n::t!("tui.labs.key_back"),
        };
        key.chars().next().unwrap_or('?')
    }

    /// The action of key `c` among `among` (the main ones, or the choice of Edit).
    pub fn from_key_in(c: char, among: &[ContribAction]) -> Option<Self> {
        among.iter().copied().find(|a| a.key() == c.to_ascii_lowercase())
    }

    pub fn from_key(c: char) -> Option<Self> {
        Self::from_key_in(c, &Self::ALL)
    }

    pub fn label(self) -> &'static str {
        match self {
            ContribAction::Share => po_i18n::t!("tui.labs.share"),
            ContribAction::Later => po_i18n::t!("tui.labs.later_contrib"),
            ContribAction::Delete => po_i18n::t!("tui.labs.delete"),
            ContribAction::Edit => po_i18n::t!("tui.labs.edit"),
            ContribAction::EditText => po_i18n::t!("tui.labs.edit_text"),
            ContribAction::EditCode => po_i18n::t!("tui.labs.edit_code"),
            ContribAction::Send => po_i18n::t!("tui.labs.send"),
            ContribAction::Back => po_i18n::t!("tui.labs.answer_no"),
        }
    }
}

/// The review of contributions, one page each, then a summary of what became of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Review {
    pub ids: Vec<u32>,
    /// The page shown: a contribution, or the summary past the last one.
    pub page: usize,
    /// What the user did with each one.
    pub done: Vec<(u32, ContribAction)>,
    /// Its text is being rewritten.
    pub rewriting: Option<u32>,
    /// Edit was chosen: its text, or its code?
    pub choosing: bool,
    /// Share was chosen: what goes where is shown, and sent only once the user says so.
    pub confirming: bool,
    /// Where it would go, said in that question.
    pub target: String,
}

impl Review {
    pub fn new(ids: Vec<u32>) -> Self {
        Self { ids, ..Self::default() }
    }

    /// The contribution on the page shown (`None` on the summary).
    pub fn current(&self) -> Option<u32> {
        self.ids.get(self.page).copied()
    }

    /// The actions offered on the page: the main ones, or those of the question asked.
    pub fn choices(&self) -> &'static [ContribAction] {
        if self.confirming {
            &ContribAction::CONFIRM
        } else if self.choosing {
            &ContribAction::EDIT
        } else {
            &ContribAction::ALL
        }
    }

    /// Back to the main actions; false if they were shown already.
    pub fn back(&mut self) -> bool {
        std::mem::replace(&mut self.choosing, false) | std::mem::replace(&mut self.confirming, false)
    }

    pub fn outcome(&self, id: u32) -> Option<ContribAction> {
        self.done.iter().find(|(i, _)| *i == id).map(|(_, a)| *a)
    }

    /// Records what became of `id`, and turns to the next one not decided yet, else the summary.
    pub fn settle(&mut self, id: u32, action: ContribAction) {
        self.done.retain(|(i, _)| *i != id);
        self.done.push((id, action));
        let n = self.ids.len();
        self.page = (1..=n)
            .map(|step| (self.page + step) % n)
            .find(|&page| self.outcome(self.ids[page]).is_none())
            .unwrap_or(n);
    }

    /// Every contribution decided: the summary shows.
    pub fn finished(&self) -> bool {
        self.page >= self.ids.len()
    }

    /// Turns the page, among the contributions (the summary comes once all are decided).
    pub fn turn(&mut self, delta: isize) {
        self.back();
        let n = self.ids.len() as isize;
        if n == 0 || self.finished() {
            return;
        }
        self.page = (self.page as isize + delta).rem_euclid(n) as usize;
    }
}

/// A key combination: modifiers and one key, up to four keys at once (`ctrl+shift+alt+y`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortcut {
    pub modifiers: KeyModifiers,
    pub code: KeyCode,
}

impl Shortcut {
    /// `ctrl+y`, `alt+shift+p`, `f3`, `ctrl+space`… Case does not matter.
    pub fn parse(raw: &str) -> Option<Self> {
        let parts: Vec<String> = raw.split('+').map(|p| p.trim().to_lowercase()).filter(|p| !p.is_empty()).collect();
        if parts.is_empty() || parts.len() > 4 {
            return None;
        }
        let mut modifiers = KeyModifiers::NONE;
        for part in &parts[..parts.len() - 1] {
            modifiers |= match part.as_str() {
                "ctrl" | "control" | "ctl" => KeyModifiers::CONTROL,
                "alt" | "option" => KeyModifiers::ALT,
                "shift" | "maj" => KeyModifiers::SHIFT,
                _ => return None,
            };
        }
        let key = parts.last()?;
        let code = match key.as_str() {
            "space" | "espace" => KeyCode::Char(' '),
            "enter" | "entree" | "entrée" => KeyCode::Enter,
            "tab" => KeyCode::Tab,
            "esc" | "escape" | "echap" | "échap" => KeyCode::Esc,
            f if f.starts_with('f') && f.len() > 1 => KeyCode::F(f[1..].parse().ok().filter(|n| (1..=24).contains(n))?),
            c if c.chars().count() == 1 => KeyCode::Char(c.chars().next()?),
            _ => return None,
        };
        Some(Self { modifiers, code })
    }

    pub fn matches(&self, key: &KeyEvent) -> bool {
        let code = match key.code {
            KeyCode::Char(c) => KeyCode::Char(c.to_ascii_lowercase()),
            other => other,
        };
        // Shift is part of a letter's case: compare it only when the shortcut asks for it.
        let mut modifiers = key.modifiers;
        if !self.modifiers.contains(KeyModifiers::SHIFT) {
            modifiers.remove(KeyModifiers::SHIFT);
        }
        code == self.code && modifiers == self.modifiers
    }

    pub fn label(&self) -> String {
        let mut parts = Vec::new();
        if self.modifiers.contains(KeyModifiers::CONTROL) {
            parts.push("Ctrl".to_owned());
        }
        if self.modifiers.contains(KeyModifiers::ALT) {
            parts.push("Alt".to_owned());
        }
        if self.modifiers.contains(KeyModifiers::SHIFT) {
            parts.push("Shift".to_owned());
        }
        parts.push(match self.code {
            KeyCode::Char(' ') => "Space".to_owned(),
            KeyCode::Char(c) => c.to_ascii_uppercase().to_string(),
            KeyCode::F(n) => format!("F{n}"),
            KeyCode::Enter => "Enter".to_owned(),
            KeyCode::Tab => "Tab".to_owned(),
            KeyCode::Esc => "Esc".to_owned(),
            _ => "?".to_owned(),
        });
        parts.join("+")
    }
}

/// The actions with a configurable shortcut, with their default.
pub const ACTIONS: &[(&str, &str)] = &[("labs", "ctrl+y"), ("pause", "ctrl+t")];

/// The shortcut of an action: the user's (`ui.json`, `keys.<action>`), else the default.
pub fn shortcut(action: &str) -> Shortcut {
    po_i18n::prefs::get_str(&format!("keys.{action}"))
        .and_then(|s| Shortcut::parse(&s))
        .or_else(|| ACTIONS.iter().find(|(a, _)| *a == action).and_then(|(_, d)| Shortcut::parse(d)))
        .unwrap_or(Shortcut { modifiers: KeyModifiers::CONTROL, code: KeyCode::Char('y') })
}

/// Minutes Po stays idle before Po Labs starts on its own (`ui.json`, `labs_idle_minutes`);
/// 0 waits for the user.
pub fn idle_minutes() -> u64 {
    po_i18n::prefs::get_str("labs_idle_minutes").and_then(|v| v.trim().parse().ok()).unwrap_or(30)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_done_in_the_users_order_one_at_a_time() {
        let mut book = Notebook::default();
        let a = book.add("first", "idea", false);
        let b = book.add("second", "bug", false);
        let c = book.add("third", "idea", false);
        assert_eq!(book.current().map(|i| i.id), Some(a));
        assert!(book.move_item(c, 0));
        assert_eq!(book.current().map(|i| i.id), Some(c));
        assert!(book.hold(c, true));
        assert_eq!(book.current().map(|i| i.id), Some(a), "a request on hold is skipped");
        assert!(book.prioritize(b));
        assert_eq!(book.current().map(|i| i.id), Some(b));
        assert!(book.prioritize(c), "first in line takes it off hold");
        assert_eq!(book.items.iter().find(|i| i.id == c).map(|i| i.status), Some(Status::Pending));
        assert!(book.move_item(c, 9), "past the end: last");
        assert_eq!(book.items.iter().rfind(|i| i.open()).map(|i| i.id), Some(c));
        assert!(!book.move_item(99, 0));
        assert!(book.current_text().starts_with(&format!("#{b} ")));
    }

    #[test]
    fn a_session_stays_with_the_request_it_worked_on() {
        let mut book = Notebook::default();
        book.add("first", "idea", false);
        book.attach_session("s1");
        book.attach_session("s1");
        assert_eq!(book.items[0].sessions, vec!["s1".to_owned()]);
        assert_eq!(book.session.as_deref(), Some("s1"));
    }

    #[test]
    fn a_trial_put_off_waits_aside_and_comes_back() {
        let mut book = Notebook::default();
        let a = book.add("first", "idea", false);
        let b = book.add("second", "idea", false);
        book.start_trial(&[a], "did it", "base1", "head1234567", Visible::AtOnce, None);
        assert!(book.park_trial().is_none(), "a change installed at once cannot wait");
        if let Some(trial) = book.trial.as_mut() {
            trial.binary = Some("trials/head12/po.exe".into());
        }
        let parked = book.park_trial().expect("parked");
        assert_eq!(parked.head, "head1234567");
        assert!(book.trial.is_none());
        assert_eq!(book.items[0].status, Status::Later);
        assert_eq!(book.current().map(|i| i.id), Some(b), "Po Labs goes on with the next request");
        assert!(book.parked("head123").is_some(), "found by the start of its head");
        assert!(book.parked("head").is_none(), "too short to be sure");
        assert!(book.unpark("head1234567", "base2", "head2", Some("trials/head2/po.exe".into())));
        let trial = book.trial.as_ref().expect("on trial again");
        assert_eq!((trial.base.as_str(), trial.head.as_str()), ("base2", "head2"));
        assert_eq!(book.items[0].status, Status::Trial);
        assert!(book.parked.is_empty());
    }

    #[test]
    fn a_trial_put_off_can_be_thrown_away_and_another_waits_for_the_one_on_trial() {
        let mut book = Notebook::default();
        let a = book.add("first", "idea", false);
        let b = book.add("second", "idea", false);
        book.start_trial(&[a], "one", "b1", "h1aaaaaaa", Visible::AtOnce, None);
        if let Some(trial) = book.trial.as_mut() {
            trial.binary = Some("x".into());
        }
        book.park_trial();
        book.start_trial(&[b], "two", "b2", "h2bbbbbbb", Visible::AtOnce, None);
        assert!(!book.unpark("h1aaaaaaa", "b3", "h3", None), "one change on trial at a time");
        let dropped = book.drop_parked("h1aaaaaaa").expect("dropped");
        assert_eq!(dropped.summary, "one");
        assert_eq!(book.items[0].status, Status::Refused);
    }

    #[test]
    fn requests_are_added_rewritten_withdrawn_and_completed() {
        let mut book = Notebook::default();
        let a = book.add("make tool calls orange", "improvement", false);
        let b = book.add("the status line forgets the branch", "bug", true);
        assert_eq!((a, b), (1, 2));
        assert!(book.update(a, Some("make tool calls orange, failures stay red"), None, None));
        assert!(book.set_status(b, Status::Dropped));
        assert_eq!(book.pending().len(), 1);
        assert!(book.pending_text().contains("#1 [improvement] make tool calls orange, failures stay red"));
        assert!(!book.update(b, Some("x"), None, None), "a withdrawn request is not rewritten");
    }

    #[test]
    fn one_change_on_trial_holds_the_next_requests_until_the_verdict() {
        let mut book = Notebook::default();
        let a = book.add("make tool calls orange", "improvement", false);
        let b = book.add("show the branch", "improvement", true);
        assert!(book.has_work());
        book.start_trial(&[a], "tool calls are orange", "base", "c1", Visible::ToolCalls, Some("po.old".into()));
        assert!(book.awaiting_verdict());
        assert!(!book.has_work(), "the next request waits for the verdict");
        assert_eq!(book.pending().len(), 1);
        // The user wants it adjusted: Po Labs has work again, on the same trial.
        assert!(book.revise("a lighter orange"));
        assert!(book.has_work() && !book.awaiting_verdict());
        assert!(book.trial_text().contains("a lighter orange"));
        book.start_trial(&[], "tool calls are light orange", "ignored", "c2", Visible::ToolCalls, None);
        let trial = book.trial.clone().unwrap();
        assert_eq!((trial.base.as_str(), trial.head.as_str(), trial.ids.clone()), ("base", "c2", vec![a]));
        assert_eq!(trial.previous.as_deref(), Some("po.old"), "the binary to go back to stays the first one");
        assert!(trial.revisions.is_empty());
        let kept = book.keep_trial().unwrap();
        assert_eq!(kept.head, "c2");
        assert!(book.trial.is_none() && book.has_work());
        // The next one is undone.
        book.start_trial(&[b], "branch shown", "c2", "c3", Visible::AtOnce, None);
        assert!(book.refuse_trial().is_some());
        assert_eq!(book.items.iter().find(|i| i.id == b).unwrap().status, Status::Refused);
        assert_eq!(book.undrafted().map(|k| k.head.as_str()), Some("c2"), "only the kept change has a contribution to write");
        assert!(!book.revise("x"), "nothing on trial to adjust");
    }

    #[test]
    fn kept_changes_are_written_then_reviewed_once_the_notebook_is_done() {
        let mut book = Notebook::default();
        let a = book.add("make tool calls orange", "improvement", false);
        let b = book.add("show the branch", "improvement", false);
        book.start_trial(&[a], "tool calls are orange", "b0", "h1", Visible::AtOnce, None);
        let kept = book.keep_trial().unwrap();
        assert_eq!(kept.id, 1);
        assert_eq!(book.undrafted().map(|k| k.id), Some(1));
        assert!(book.has_work(), "the contribution is written before the next request");
        assert!(!book.review_ready());
        let draft = Draft { title: "Orange tool calls".into(), description: "…".into(), category: "appearance".into(), user_summary: "Les appels d'outils sont orange.".into() };
        assert!(book.set_draft(1, draft, false, vec!["crates/po-tui/src/render.rs".into()]));
        assert!(book.undrafted().is_none());
        assert!(!book.review_ready(), "a request still waits");
        book.set_status(b, Status::Dropped);
        assert!(book.review_ready());
        assert!(book.set_share(1, Share::Aside));
        assert!(!book.review_ready() && book.aside().len() == 1);
        assert!(book.set_share(1, Share::Shared("https://example.invalid/pull/1".into())));
        assert!(book.aside().is_empty() && book.to_review().is_empty());
    }

    #[test]
    fn the_text_of_a_contribution_is_read_even_with_words_around_it() {
        let reply = "Here it is:\n```json\n{\"title\": \"Orange tool calls\", \"description\": \"Makes them orange.\", \"category\": \"appearance\", \"core\": false, \"user_summary\": \"Les outils sont orange.\"}\n```";
        let (draft, core) = parse_draft(reply).unwrap();
        assert_eq!((draft.title.as_str(), draft.category.as_str(), core), ("Orange tool calls", "appearance", false));
        assert!(parse_draft("no json").is_none());
        assert!(parse_draft("{\"title\": \"\"}").is_none(), "a text without title is not one");
    }

    #[test]
    fn changing_a_contribution_s_code_reopens_it_and_writes_it_again_once_kept() {
        let mut book = Notebook::default();
        let a = book.add("make tool calls orange", "improvement", false);
        book.start_trial(&[a], "tool calls are orange", "b0", "h1", Visible::AtOnce, None);
        book.keep_trial();
        book.set_draft(1, Draft { title: "Orange tool calls".into(), ..Draft::default() }, false, vec!["a.rs".into()]);
        book.set_share(1, Share::Aside);
        assert!(book.reopen(1, "h3", Some("po.old".into())));
        let trial = book.trial.clone().unwrap();
        assert!(trial.untouched() && book.awaiting_verdict());
        assert!(book.keep_trial().is_none() && book.refuse_trial().is_none(), "a contribution's code ends otherwise");
        // Po Labs adjusts it: the same contribution, its new head.
        book.revise("a lighter orange");
        book.start_trial(&[], "light orange", "", "h4", Visible::ToolCalls, Some("po.older".into()));
        let trial = book.trial.clone().unwrap();
        assert_eq!((trial.base.as_str(), trial.head.as_str(), trial.contribution, trial.previous.as_deref()), ("h1", "h4", Some(1), Some("po.old")));
        assert!(!trial.untouched());
        assert_eq!(book.finish_contribution(true, &[(2, "h4".into(), "h5".into())]), Some(1));
        let kept = &book.kept[0];
        assert_eq!((kept.head.as_str(), kept.share.clone()), ("h4", Share::Ready));
        assert!(kept.draft.is_none(), "its text is written again from the new code");
        assert_eq!(book.undrafted().map(|k| k.id), Some(1));
        assert_eq!(book.items[0].status, Status::Done, "its request stays done");
    }

    #[test]
    fn the_review_goes_from_one_contribution_to_the_next_then_sums_up() {
        let mut review = Review::new(vec![1, 2, 3]);
        assert_eq!(review.current(), Some(1));
        review.turn(-1);
        assert_eq!(review.current(), Some(3), "the pages turn round");
        review.settle(3, ContribAction::Later);
        assert_eq!(review.current(), Some(1), "on to one not decided yet");
        review.settle(1, ContribAction::Share);
        assert_eq!(review.current(), Some(2));
        review.settle(2, ContribAction::Delete);
        assert!(review.finished() && review.current().is_none());
        assert_eq!(review.outcome(3), Some(ContribAction::Later));
    }

    #[test]
    fn two_po_changing_the_notebook_at_once_keep_both_changes_and_one_holds_po_labs() {
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: set once, before any thread of this test; Po Labs files then go to a temporary folder.
        unsafe { std::env::set_var("APPDATA", dir.path()) };
        let threads: Vec<_> = (0..8)
            .map(|n| std::thread::spawn(move || Notebook::modify(|b| b.add(&format!("request {n}"), "idea", false)).unwrap()))
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(Notebook::load().pending().len(), 8, "no change lost");

        assert_eq!(claim("a", "project-a", true, "edit view.rs", false).unwrap().session, "a");
        assert_eq!(claim("b", "project-b", false, "", false).unwrap().session, "a", "held by A");
        assert_eq!(claim("b", "project-b", false, "", true).unwrap().session, "a", "not taken while A works");
        claim("a", "project-a", false, "", false).unwrap();
        assert_eq!(claim("b", "project-b", false, "", true).unwrap().session, "b", "taken on demand once A rests");
        release("a");
        assert_eq!(lease().unwrap().session, "b", "A no longer lets go of what B holds");
        release("b");
        assert!(lease().is_none());
        mark_installed("abc");
        assert!(installed_mark().ends_with("abc\n"));
    }

    #[test]
    fn shortcuts_of_one_to_four_keys() {
        let y = Shortcut::parse("Ctrl+Y").unwrap();
        assert!(y.matches(&KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL)));
        assert!(!y.matches(&KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)));
        let combo = Shortcut::parse("ctrl+alt+shift+p").unwrap();
        assert!(combo.matches(&KeyEvent::new(KeyCode::Char('P'), KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT)));
        assert_eq!(combo.label(), "Ctrl+Alt+Shift+P");
        assert_eq!(Shortcut::parse("f3").unwrap().code, KeyCode::F(3));
        assert!(Shortcut::parse("ctrl+alt+shift+meta+y").is_none(), "five keys");
        assert!(Shortcut::parse("hyper+y").is_none());
    }
}
