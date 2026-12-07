//! How reliable each model has been, per kind of task (a pack's roles): what Po saw it do on this
//! PC. Three signs, kept per model and role:
//! - its runs: a subagent that brought a result back, a turn that ended without an error;
//! - its tool calls: those that failed by its own doing (arguments that do not read, an edit that
//!   does not match, a tool it may not use) - not those the user refused, nor a shell exiting
//!   non-zero, which is how the work goes;
//! - the user's votes: a task replayed by other models (`/replay`), the result kept wins, the
//!   others compared lose.
//!
//! The score weighs them, each smoothed so that a model seen twice is not judged on two runs.
//! Nothing is recorded until Po names the file ([`set_book`]): tests and tools leave the user's
//! own figures alone.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::pack::Role;

/// The latest results kept per model and role, for the trend.
const RECENT: usize = 30;

static BOOK: Mutex<Option<PathBuf>> = Mutex::new(None);
/// Writes are serialized: two subagents finishing at once must not lose one another's result.
static WRITE: Mutex<()> = Mutex::new(());

/// Where the figures are kept; recording starts with it.
pub fn set_book(path: impl Into<PathBuf>) {
    *BOOK.lock().unwrap_or_else(|e| e.into_inner()) = Some(path.into());
}

/// The file Po keeps them in.
pub fn default_book() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("PO_RELIABILITY") {
        return Some(PathBuf::from(path));
    }
    dirs::config_dir().map(|d| d.join("po").join("reliability.json"))
}

/// The book the tests of this process share: one path for all of them, set once (the book is
/// the process's, and tests run side by side).
#[cfg(test)]
pub(crate) fn test_book() -> PathBuf {
    static ONCE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| {
        let path = std::env::temp_dir().join(format!("po-reliability-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        set_book(&path);
        path
    })
    .clone()
}

fn book_path() -> Option<PathBuf> {
    BOOK.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// One model in one role, as seen.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tally {
    /// Runs ended (a subagent's task, a turn).
    pub runs: u64,
    /// Of those, the ones that brought a result.
    pub completed: u64,
    /// Tool calls made.
    pub calls: u64,
    /// Of those, the ones that failed by its doing.
    pub faults: u64,
    /// Replays where its result was kept.
    pub wins: u64,
    /// Replays where another's was.
    pub losses: u64,
    /// The latest runs, oldest first: `true` for a result.
    pub recent: Vec<bool>,
    /// When it was last seen (seconds since 1970).
    pub last: u64,
}

/// A model's entry: its name as first seen, its roles by key.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelBook {
    pub name: String,
    pub roles: BTreeMap<String, Tally>,
}

/// Every model seen, by [`model_key`].
pub type Book = BTreeMap<String, ModelBook>;

/// A model's name the same way whoever names it: a llama.cpp server is known by its file's path,
/// a pack by its file's name.
pub fn model_key(model: &str) -> String {
    let name = model.rsplit(['/', '\\']).next().unwrap_or(model);
    let name = name.strip_suffix(".gguf").or_else(|| name.strip_suffix(".GGUF")).unwrap_or(name);
    name.to_lowercase()
}

fn shown_name(model: &str) -> String {
    let name = model.rsplit(['/', '\\']).next().unwrap_or(model);
    name.strip_suffix(".gguf").or_else(|| name.strip_suffix(".GGUF")).unwrap_or(name).to_owned()
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The figures as they stand (empty when none were kept).
pub fn load() -> Book {
    book_path().map(|p| read(&p)).unwrap_or_default()
}

fn read(path: &std::path::Path) -> Book {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn change(f: impl FnOnce(&mut Book)) {
    let Some(path) = book_path() else { return };
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut book = read(&path);
    f(&mut book);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(&book) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

fn tally<'a>(book: &'a mut Book, model: &str, role: Role) -> &'a mut Tally {
    let entry = book.entry(model_key(model)).or_insert_with(|| ModelBook { name: shown_name(model), roles: BTreeMap::new() });
    let tally = entry.roles.entry(role.key().to_owned()).or_default();
    tally.last = now();
    tally
}

impl Tally {
    fn run(&mut self, ok: bool) {
        self.runs += 1;
        if ok {
            self.completed += 1;
        }
        self.recent.push(ok);
        if self.recent.len() > RECENT {
            self.recent.remove(0);
        }
    }
}

/// A run of `model` in `role` ended: with a result or not, after `calls` tool calls of which
/// `faults` failed by its doing.
pub fn record_run(model: &str, role: Role, ok: bool, calls: u64, faults: u64) {
    if model.is_empty() {
        return;
    }
    change(|book| {
        let tally = tally(book, model, role);
        tally.run(ok);
        tally.calls += calls;
        tally.faults += faults.min(calls);
    });
}

/// Tool calls of `model` in `role`, outside a run counted with [`record_run`] (a turn's steps).
pub fn record_calls(model: &str, role: Role, calls: u64, faults: u64) {
    if model.is_empty() || calls == 0 {
        return;
    }
    change(|book| {
        let tally = tally(book, model, role);
        tally.calls += calls;
        tally.faults += faults.min(calls);
    });
}

/// The user compared results of one task: `winner`'s was kept, `losers`' were not.
pub fn record_vote(role: Role, winner: &str, losers: &[String]) {
    change(|book| {
        tally(book, winner, role).wins += 1;
        for loser in losers.iter().filter(|l| model_key(l) != model_key(winner)) {
            tally(book, loser, role).losses += 1;
        }
    });
}

/// How sure the score is, from how much was seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Confidence {
    Low,
    Medium,
    High,
}

impl Confidence {
    pub fn key(self) -> &'static str {
        match self {
            Confidence::Low => "low",
            Confidence::Medium => "medium",
            Confidence::High => "high",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Confidence::Low => po_i18n::t!("reliability.confidence.low"),
            Confidence::Medium => po_i18n::t!("reliability.confidence.medium"),
            Confidence::High => po_i18n::t!("reliability.confidence.high"),
        }
    }
}

/// A model's reliability in a role.
#[derive(Debug, Clone, PartialEq)]
pub struct Score {
    /// 0 to 100.
    pub value: u8,
    /// Its runs that brought a result, smoothed (0 to 1); `None` before any run.
    pub completion: Option<f64>,
    /// Its tool calls that did not fail by its doing, smoothed.
    pub accuracy: Option<f64>,
    /// Its share of the votes, smoothed.
    pub votes: Option<f64>,
    pub confidence: Confidence,
}

/// The weights of the three signs, renormalized over those there are: the user's votes are the
/// surest sign, then whether the work got done, then how cleanly.
const W_COMPLETION: f64 = 0.45;
const W_ACCURACY: f64 = 0.25;
const W_VOTES: f64 = 0.30;

/// A share with a prior of one success and one failure (Laplace): two runs out of two make 75 %,
/// not 100 %.
fn smoothed(good: u64, total: u64) -> Option<f64> {
    (total > 0).then(|| (good as f64 + 1.0) / (total as f64 + 2.0))
}

/// The score of a tally; `None` when nothing was seen.
pub fn score(tally: &Tally) -> Option<Score> {
    let completion = smoothed(tally.completed, tally.runs);
    let accuracy = smoothed(tally.calls.saturating_sub(tally.faults), tally.calls);
    let votes = smoothed(tally.wins, tally.wins + tally.losses);
    let parts = [(completion, W_COMPLETION), (accuracy, W_ACCURACY), (votes, W_VOTES)];
    let weight: f64 = parts.iter().filter(|(v, _)| v.is_some()).map(|(_, w)| w).sum();
    if weight == 0.0 {
        return None;
    }
    let value = parts.iter().filter_map(|(v, w)| v.map(|v| v * w)).sum::<f64>() / weight;
    // A vote says more than a run: the user looked at the result.
    let seen = tally.runs + 3 * (tally.wins + tally.losses);
    let confidence = match seen {
        0..5 => Confidence::Low,
        5..20 => Confidence::Medium,
        _ => Confidence::High,
    };
    Some(Score { value: (value * 100.0).round().clamp(0.0, 100.0) as u8, completion, accuracy, votes, confidence })
}

/// One model in one role, ranked.
#[derive(Debug, Clone, PartialEq)]
pub struct Ranked {
    pub key: String,
    pub name: String,
    pub tally: Tally,
    pub score: Score,
}

/// The models seen in `role`, best first (by score, then by how much was seen).
pub fn ranking(book: &Book, role: Role) -> Vec<Ranked> {
    let mut list: Vec<Ranked> = book
        .iter()
        .filter_map(|(key, model)| {
            let tally = model.roles.get(role.key())?.clone();
            let score = score(&tally)?;
            Some(Ranked { key: key.clone(), name: model.name.clone(), tally, score })
        })
        .collect();
    list.sort_by(|a, b| {
        b.score.value.cmp(&a.score.value).then(b.score.confidence.cmp(&a.score.confidence)).then(a.name.cmp(&b.name))
    });
    list
}

/// A model's score in each role where it was seen.
pub fn of(book: &Book, model: &str) -> Vec<(Role, Score)> {
    let Some(entry) = book.get(&model_key(model)) else { return Vec::new() };
    Role::ALL.into_iter().filter_map(|role| Some((role, score(entry.roles.get(role.key())?)?))).collect()
}

/// The best model seen in `role` among `candidates`, if any was seen there with some confidence.
pub fn best_of(book: &Book, role: Role, candidates: &[String]) -> Option<String> {
    ranking(book, role)
        .into_iter()
        .filter(|r| r.score.confidence > Confidence::Low)
        .find(|r| candidates.iter().any(|c| model_key(c) == r.key))
        .map(|r| r.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(runs: u64, completed: u64, calls: u64, faults: u64, wins: u64, losses: u64) -> Tally {
        Tally { runs, completed, calls, faults, wins, losses, ..Tally::default() }
    }

    #[test]
    fn a_score_weighs_what_was_seen_and_says_how_sure_it_is() {
        assert_eq!(score(&Tally::default()), None, "nothing seen, no score");
        let two = score(&seen(2, 2, 0, 0, 0, 0)).unwrap();
        assert_eq!(two.value, 75, "two runs out of two are not 100 %");
        assert_eq!(two.confidence, Confidence::Low);
        let steady = score(&seen(40, 38, 200, 4, 0, 0)).unwrap();
        let clumsy = score(&seen(40, 38, 200, 60, 0, 0)).unwrap();
        assert!(steady.value > clumsy.value, "failed calls cost: {} vs {}", steady.value, clumsy.value);
        assert_eq!(steady.confidence, Confidence::High);
        let liked = score(&seen(10, 9, 50, 2, 5, 0)).unwrap();
        let disliked = score(&seen(10, 9, 50, 2, 0, 5)).unwrap();
        assert!(liked.value > disliked.value + 20, "the votes count: {} vs {}", liked.value, disliked.value);
        assert_eq!(disliked.confidence, Confidence::High, "five votes and ten runs");
    }

    #[test]
    fn the_figures_are_kept_per_model_and_role_and_ranked() {
        test_book();
        for _ in 0..6 {
            record_run("E:/models/Alpha-7B-Q4_K_M.gguf", Role::Test, true, 3, 0);
            record_run("beta-3b", Role::Test, false, 4, 2);
        }
        record_calls("alpha-7b-q4_k_m", Role::Build, 5, 1);
        record_vote(Role::Test, "beta-3b", &["Alpha-7B-Q4_K_M".to_owned(), "beta-3b".to_owned()]);
        let book = load();
        let alpha = &book["alpha-7b-q4_k_m"];
        assert_eq!(alpha.name, "Alpha-7B-Q4_K_M", "a path and a name are one model");
        assert_eq!(alpha.roles["test"].runs, 6);
        assert_eq!(alpha.roles["test"].losses, 1);
        assert_eq!(alpha.roles["build"].calls, 5);
        assert_eq!(book["beta-3b"].roles["test"].wins, 1);
        assert_eq!(book["beta-3b"].roles["test"].losses, 0, "the winner is not among the losers");
        // Other tests of the process may record their own models meanwhile: only these two count.
        let ranked: Vec<String> =
            ranking(&book, Role::Test).into_iter().map(|r| r.name).filter(|n| n == "Alpha-7B-Q4_K_M" || n == "beta-3b").collect();
        assert_eq!(ranked, ["Alpha-7B-Q4_K_M", "beta-3b"]);
        assert_eq!(of(&book, "beta-3b").len(), 1);
        assert_eq!(best_of(&book, Role::Test, &["beta-3b".to_owned()]).as_deref(), Some("beta-3b"));
        assert_eq!(best_of(&book, Role::Build, &["alpha-7b-q4_k_m".to_owned()]), None, "calls alone: not sure enough");
    }
}
