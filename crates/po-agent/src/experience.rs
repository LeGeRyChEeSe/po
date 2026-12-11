//! What Po learns of a local model by using it on this PC: how fast it really writes and reads,
//! measured at every answer, kept per model and per machine (its cards and memory). A model's
//! estimate gives way to these figures once there are enough of them.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

/// The samples kept per figure: the latest ones, so that a new driver or engine shows.
const KEPT: usize = 40;
/// An answer shorter than this says little of the writing speed.
const MIN_WRITTEN: u64 = 32;
/// A prompt read shorter than this measures the server's latency, not its reading.
const MIN_READ: u64 = 512;

/// What this machine is, as far as a model's speed goes: set once by Po at its start.
static MACHINE: Mutex<Option<String>> = Mutex::new(None);
/// Writes are serialized: two sessions measuring at once must not lose one another's sample.
static WRITE: Mutex<()> = Mutex::new(());

/// Sets the machine's signature (its cards, its memory): figures of another machine are not used.
pub fn set_machine(signature: impl Into<String>) {
    *MACHINE.lock().unwrap_or_else(|e| e.into_inner()) = Some(signature.into());
}

fn machine() -> String {
    MACHINE.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// One model on one machine, as measured.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Measured {
    /// Answers measured.
    pub answers: u64,
    /// Tokens written per second, latest samples.
    pub writing: Vec<f64>,
    /// Prompt tokens read per second (cache aside), latest samples.
    pub reading: Vec<f64>,
    /// Seconds before the first token, latest samples.
    pub first_token: Vec<f64>,
    /// The longest prompt it read here, in tokens.
    pub longest_prompt: u64,
    /// When it was last measured (seconds since 1970).
    pub last: u64,
    /// Its summaries of a conversation (compactions), latest ones: what they took.
    pub summaries: Vec<Summary>,
}

/// One summary written by a model: how much it summed up, how long it took, and whether the
/// conversation was already in the server's cache (then it only writes, it does not reread).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Summary {
    pub tokens: u64,
    pub secs: f64,
    pub cached: bool,
}

/// What a summary is expected to be long, with what thinking goes before it, when nothing was
/// measured of the model's summaries yet.
const SUMMARY_GUESS: f64 = 2000.0;

impl Measured {
    /// How long a summary of `tokens` should take this model, in seconds: from its own summaries
    /// of the same kind, else from how fast it reads and writes. `None`: nothing to go by.
    pub fn summary_secs(&self, tokens: u64, cached: bool) -> Option<f64> {
        let alike: Vec<&Summary> = self.summaries.iter().filter(|s| s.cached == cached && s.tokens > 0).collect();
        if !alike.is_empty() {
            // From the cache, it only writes: about as long whatever was summed up. Otherwise
            // the rereading dominates, in proportion to what is read.
            return if cached {
                Self::median(&alike.iter().map(|s| s.secs).collect::<Vec<_>>())
            } else {
                Self::median(&alike.iter().map(|s| s.secs / s.tokens as f64).collect::<Vec<_>>()).map(|per| per * tokens as f64)
            };
        }
        let write = SUMMARY_GUESS / Self::median(&self.writing).filter(|v| *v > 0.0)?;
        let read = if cached { 0.0 } else { tokens as f64 / Self::median(&self.reading).filter(|v| *v > 0.0)? };
        Some(write + read)
    }
}

/// Records what a summary of `tokens` took `model` on this machine.
pub fn record_summary(model: &str, tokens: u64, secs: f64, cached: bool) {
    let machine = machine();
    if model.is_empty() || machine.is_empty() || tokens == 0 || secs <= 0.0 {
        return;
    }
    let Some(path) = path() else { return };
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut book = load();
    let entry = book.entry(key(model, &machine)).or_default();
    entry.summaries.push(Summary { tokens, secs: (secs * 10.0).round() / 10.0, cached });
    if entry.summaries.len() > KEPT {
        entry.summaries.remove(0);
    }
    save(&path, &book);
}

fn save(path: &std::path::Path, book: &Book) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(book) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

impl Measured {
    /// The middle sample: steadier than a mean against one slow answer.
    pub fn median(samples: &[f64]) -> Option<f64> {
        if samples.is_empty() {
            return None;
        }
        let mut sorted = samples.to_vec();
        sorted.sort_by(|a, b| a.total_cmp(b));
        Some(sorted[sorted.len() / 2])
    }
}

fn path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("PO_EXPERIENCE") {
        return Some(PathBuf::from(path));
    }
    dirs::config_dir().map(|d| d.join("po").join("experience.json"))
}

type Book = BTreeMap<String, Measured>;

fn load() -> Book {
    path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// A model's name the same way whoever names it: a llama.cpp server is known by its file's path,
/// the catalog by its file's name - both are its file's name, without folder or extension.
fn model_key(model: &str) -> String {
    let name = model.rsplit(['/', '\\']).next().unwrap_or(model);
    let name = name.strip_suffix(".gguf").or_else(|| name.strip_suffix(".GGUF")).unwrap_or(name);
    name.to_lowercase()
}

fn key(model: &str, machine: &str) -> String {
    format!("{}|{machine}", model_key(model))
}

/// Records one answer of `model` on this machine.
pub fn record(model: &str, written: u64, writing_tok_s: f64, read: u64, reading_tok_s: f64, first_token: f64) {
    if model.is_empty() || (written < MIN_WRITTEN && read < MIN_READ) {
        return;
    }
    let machine = machine();
    if machine.is_empty() {
        return;
    }
    let Some(path) = path() else { return };
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut book = load();
    let entry = book.entry(key(model, &machine)).or_default();
    entry.answers += 1;
    let push = |list: &mut Vec<f64>, value: f64| {
        list.push((value * 10.0).round() / 10.0);
        if list.len() > KEPT {
            list.remove(0);
        }
    };
    if written >= MIN_WRITTEN && writing_tok_s > 0.0 {
        push(&mut entry.writing, writing_tok_s);
    }
    if read >= MIN_READ && reading_tok_s > 0.0 {
        push(&mut entry.reading, reading_tok_s);
        push(&mut entry.first_token, first_token);
    }
    entry.longest_prompt = entry.longest_prompt.max(read);
    entry.last = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    save(&path, &book);
}

/// What was measured of `model` on this machine, if anything.
pub fn of(model: &str) -> Option<Measured> {
    let machine = machine();
    if machine.is_empty() {
        return None;
    }
    load().remove(&key(model, &machine))
}

#[cfg(test)]
mod tests {
    use super::{Measured, Summary};

    /// A summary's time comes from the model's own summaries of the same kind, else from its
    /// speeds; with nothing measured, no figure is made up.
    #[test]
    fn a_summarys_time_is_learned_then_guessed_from_speeds() {
        let speeds = Measured { writing: vec![20.0], reading: vec![1000.0], ..Default::default() };
        assert_eq!(speeds.summary_secs(50_000, true), Some(100.0), "2000 tokens written at 20 tok/s");
        assert_eq!(speeds.summary_secs(50_000, false), Some(150.0), "and 50k read at 1000 tok/s");
        assert_eq!(Measured::default().summary_secs(50_000, false), None);
        let learned = Measured {
            summaries: vec![Summary { tokens: 10_000, secs: 30.0, cached: false }, Summary { tokens: 40_000, secs: 70.0, cached: true }],
            ..speeds
        };
        assert_eq!(learned.summary_secs(20_000, false), Some(60.0), "3 s per 1000 tokens reread");
        assert_eq!(learned.summary_secs(90_000, true), Some(70.0), "from the cache, it only writes");
    }

    /// Answers are kept per model and machine; short ones count for nothing; another machine's
    /// figures are not this one's.
    #[test]
    fn a_models_speed_is_learned_on_this_machine() {
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: only this test reads PO_EXPERIENCE.
        unsafe { std::env::set_var("PO_EXPERIENCE", dir.path().join("experience.json")) };
        super::set_machine("4070S+3070Ti/64G");
        super::record("m", 5, 90.0, 10, 0.0, 0.1);
        assert!(super::of("m").is_none(), "a tiny answer says nothing");
        super::record("m", 400, 90.0, 4000, 2000.0, 2.0);
        super::record("m", 300, 100.0, 100, 50.0, 0.3);
        super::record("m", 500, 80.0, 6000, 1800.0, 3.3);
        let m = super::of("m").unwrap();
        assert_eq!(m.answers, 3);
        assert_eq!(super::Measured::median(&m.writing), Some(90.0));
        assert_eq!(m.reading, vec![2000.0, 1800.0], "a short prompt does not measure reading");
        assert_eq!(m.longest_prompt, 6000);
        super::set_machine("another PC");
        assert!(super::of("m").is_none());
        super::set_machine("4070S+3070Ti/64G");
        super::record(r"D:\Models\Qwen3.5-2B-Q4_K_M.gguf", 300, 92.0, 0, 0.0, 0.2);
        assert_eq!(super::of("Qwen3.5-2B-Q4_K_M").map(|m| m.answers), Some(1), "the path and the name are one model");
    }
}
