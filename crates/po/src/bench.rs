//! Po's benchmarks: how fast a model reads and writes on this PC, how it keeps a long context,
//! how right it is - kept per model, engine settings and machine (`%APPDATA%\po\bench.json`), to
//! compare models and settings on the hardware that runs them.
//!
//! Po measures speed and long context itself, on the local model loaded now (`po bench run`, the
//! app's Bancs page): its prompts are Po's own source, so every PC reads the same text. Scores
//! measured elsewhere (HumanEval, editing tasks) are brought in with `po bench import`.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use po_i18n::t;
use po_wire::{BenchInfo, BenchLong};
use serde_json::{Value, json};

/// The text the prompts are cut from: the same on every PC.
const CORPUS: &str = include_str!("../../po-agent/src/lib.rs");
/// Characters per token of that text, about (code): the prompts are sized with it, and the server
/// says how many tokens they really were.
const CHARS_PER_TOKEN: usize = 3;

fn path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("PO_BENCH").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    dirs::config_dir().map(|d| d.join("po").join("bench.json"))
}

/// The models measured, the latest first.
pub fn all() -> Vec<BenchInfo> {
    let mut list: Vec<BenchInfo> = path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    list.sort_by(|a, b| b.date.cmp(&a.date));
    list
}

fn save(list: &[BenchInfo]) -> Result<(), String> {
    let path = path().ok_or("no folder for Po's settings")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(list).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

/// Keeps a measure; one with the same id replaces it.
pub fn add(info: BenchInfo) -> Result<(), String> {
    let mut list = all();
    list.retain(|b| b.id != info.id);
    list.push(info);
    save(&list)
}

pub fn remove(id: &str) -> Result<bool, String> {
    let mut list = all();
    let before = list.len();
    list.retain(|b| b.id != id);
    save(&list)?;
    Ok(list.len() < before)
}

/// Brings in measures written elsewhere (a JSON list of [`BenchInfo`]); how many.
pub fn import(file: &str) -> Result<usize, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
    let list: Vec<BenchInfo> = serde_json::from_str(&text).map_err(|e| format!("{file}: {e}"))?;
    let n = list.len();
    for mut info in list {
        if info.source.is_empty() {
            info.source = "import".into();
        }
        add(info)?;
    }
    Ok(n)
}

/// A prompt of about `tokens` tokens of the corpus, from `start` (characters).
pub(crate) fn slice(tokens: usize, start: usize) -> String {
    let want = tokens * CHARS_PER_TOKEN;
    let mut text = String::with_capacity(want);
    let mut at = start % CORPUS.len();
    while text.len() < want {
        let end = (at + want - text.len()).min(CORPUS.len());
        let end = (end..=CORPUS.len()).find(|&i| CORPUS.is_char_boundary(i)).unwrap_or(CORPUS.len());
        let begin = (0..=at).rev().find(|&i| CORPUS.is_char_boundary(i)).unwrap_or(0);
        text.push_str(&CORPUS[begin..end]);
        at = if end >= CORPUS.len() { 0 } else { end };
    }
    text
}

/// One answer: tokens read and written, and the server's own speeds (or the clock's).
pub(crate) struct Measure {
    read: u64,
    read_tps: f64,
    write_tps: f64,
    pub(crate) text: String,
}

pub(crate) async fn ask(client: &reqwest::Client, port: u16, prompt: &str, max_tokens: u32) -> Result<Measure, String> {
    let body = json!({
        "messages": [{"role": "user", "content": prompt}],
        "max_tokens": max_tokens, "temperature": 0, "reasoning_effort": "off",
        "chat_template_kwargs": {"enable_thinking": false}, "cache_prompt": false, "stream": false,
    });
    let started = Instant::now();
    let reply: Value = client
        .post(format!("http://127.0.0.1:{port}/v1/chat/completions"))
        .json(&body)
        .timeout(Duration::from_secs(1800))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let seconds = started.elapsed().as_secs_f64().max(0.001);
    let usage = &reply["usage"];
    let read = usage["prompt_tokens"].as_u64().unwrap_or(0);
    let written = usage["completion_tokens"].as_u64().unwrap_or(0);
    let timings = &reply["timings"];
    let read_tps = timings["prompt_per_second"].as_f64().unwrap_or(read as f64 / seconds);
    let write_tps = timings["predicted_per_second"].as_f64().unwrap_or(written as f64 / seconds);
    let text = reply["choices"][0]["message"]["content"].as_str().unwrap_or("").to_owned();
    if written == 0 && text.is_empty() {
        return Err(reply["error"]["message"].as_str().unwrap_or("no answer").to_owned());
    }
    Ok(Measure { read, read_tps, write_tps, text })
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    Some((values[values.len() / 2] * 10.0).round() / 10.0)
}

/// What a measure in progress is doing, for the app.
static RUNNING: Mutex<Option<String>> = Mutex::new(None);

pub fn running() -> Option<String> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn step(text: impl Into<String>) {
    let text = text.into();
    eprintln!("  {text}");
    *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = Some(text);
}

/// The three facts hidden in a long prompt (start, middle, end) and the question about them.
fn with_needles(tokens: usize) -> (String, [&'static str; 3]) {
    let codes = ["PANDA-7319", "BAMBOU-2846", "NUAGE-5502"];
    let body = slice(tokens, 0);
    let third = body.len() / 3;
    let cut = |i: usize| (i..body.len()).find(|&j| body.is_char_boundary(j)).unwrap_or(body.len());
    let (a, b) = (cut(third), cut(2 * third));
    let prompt = format!(
        "// Code secret A : {}\n{}\n// Code secret B : {}\n{}\n// Code secret C : {}\n{}\n\nDonne les trois codes secrets A, B et C cachés dans ce texte, sur une ligne.",
        codes[0], &body[..a], codes[1], &body[a..b], codes[2], &body[b..]
    );
    (prompt, codes)
}

/// Measures the model served on `port`: writing (3 answers of 300 tokens on a short prompt),
/// reading (a 16k prompt), and long prompts with three facts to find (32k, and 64k, 100k when the
/// model's context holds them). Kept, and returned.
pub async fn measure(port: u16, model: &str, engine: &str, context: u32, label: &str) -> Result<BenchInfo, String> {
    let client = reqwest::Client::new();
    let result = async {
        let mut writes = Vec::new();
        for i in 0..3 {
            step(t!("bench.step.write", n = i + 1));
            let m = ask(&client, port, &format!("{}\n\nExplique ce que fait ce code, en détail.", slice(1500, 40_000 * i)), 300).await?;
            writes.push(m.write_tps);
        }
        step(t!("bench.step.read"));
        let read = ask(&client, port, &format!("{}\n\nRésume ce code en une phrase.", slice(16_000, 0)), 64).await?;
        let mut long = Vec::new();
        // The long prompts the model's context holds; at least one, three quarters of it.
        let mut sizes: Vec<u64> = [32_000u64, 64_000, 100_000].into_iter().filter(|s| context == 0 || s + 2_000 <= context as u64).collect();
        if sizes.is_empty() && context > 8_000 {
            sizes.push(u64::from(context) * 3 / 4);
        }
        for size in sizes {
            step(t!("bench.step.long", size = size / 1000));
            let (prompt, codes) = with_needles(size as usize);
            match ask(&client, port, &prompt, 200).await {
                Ok(m) => {
                    let found = codes.iter().filter(|c| m.text.contains(*c)).count();
                    long.push(BenchLong { tokens: m.read, read_tps: (m.read_tps * 10.0).round() / 10.0, write_tps: (m.write_tps * 10.0).round() / 10.0, needles: format!("{found}/3") });
                }
                Err(e) => {
                    long.push(BenchLong { tokens: size, needles: format!("erreur : {e}"), ..Default::default() });
                    break;
                }
            }
        }
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
        Ok::<_, String>(BenchInfo {
            id: format!("{model}|{label}|{now}"),
            model: model.to_owned(),
            label: label.to_owned(),
            engine: engine.to_owned(),
            settings: String::new(),
            machine: crate::machine_signature(),
            date: now,
            write_tps: median(writes),
            read_tps: Some((read.read_tps * 10.0).round() / 10.0),
            long,
            source: "po".into(),
            ..Default::default()
        })
    }
    .await;
    *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let info = result?;
    add(info.clone())?;
    Ok(info)
}

/// A short measure of the model served on `port`, for the optimization: writing (median of two
/// answers of 200 tokens) and reading (a 6k prompt).
pub async fn quick_measure(port: u16) -> Result<(f64, f64), String> {
    let client = reqwest::Client::new();
    // A first answer not counted: right after a start, the engine fills its caches and its first
    // answer can be far slower or faster than the next ones with the same settings (2026-12-07:
    // Strata's own settings 62.8 then 56.0 t/s). Then the median of three.
    ask(&client, port, &format!("{}\n\nExplique ce code.", slice(400, 40_000)), 48).await?;
    let mut writes = Vec::new();
    for i in 0..3 {
        let m = ask(&client, port, &format!("{}\n\nExplique ce que fait ce code, en détail.", slice(800, 20_000 * i)), 200).await?;
        writes.push(m.write_tps);
    }
    let read = ask(&client, port, &format!("{}\n\nRésume ce code en une phrase.", slice(6_000, 0)), 32).await?;
    Ok((median(writes).unwrap_or(0.0), (read.read_tps * 10.0).round() / 10.0))
}

/// The local model loaded now (the first one), for a measure.
pub async fn loaded() -> Option<po_wire::LoadedModel> {
    crate::running::loaded_with(&[]).await.into_iter().next()
}

/// Starts a measure of the loaded model in the background (the service's, for the phone).
pub fn start(label: Option<String>) -> Result<(), String> {
    if running().is_some() {
        return Err(t!("bench.busy").to_owned());
    }
    step(t!("bench.step.start"));
    tokio::spawn(async move {
        let Some(model) = loaded().await else {
            *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return;
        };
        let label = label.unwrap_or_else(|| model.quant.clone().unwrap_or_default());
        let _ = measure(model.port, &model.id, &model.engine, model.context, &label).await;
    });
    Ok(())
}

fn line(b: &BenchInfo) -> String {
    let mut parts = Vec::new();
    if let Some(w) = b.write_tps {
        parts.push(t!("bench.list.write", tps = format!("{w:.0}")).to_owned());
    }
    if let Some(r) = b.read_tps {
        parts.push(t!("bench.list.read", tps = format!("{r:.0}")).to_owned());
    }
    if let (Some(ok), Some(total)) = (b.humaneval_ok, b.humaneval_total) {
        parts.push(format!("HumanEval {ok}/{total}"));
    }
    if let (Some(ok), Some(total)) = (b.edit_ok, b.edit_total) {
        parts.push(t!("bench.list.edit", ok = ok, total = total).to_owned());
    }
    for l in &b.long {
        parts.push(format!("{}k {}", l.tokens / 1000, l.needles));
    }
    parts.join(" · ")
}

/// `po bench …`: `list` (default), `run [label]`, `import <file>`, `remove <id>`.
pub async fn command(argument: Option<&str>) -> Result<(), String> {
    let words: Vec<&str> = argument.unwrap_or("").split_whitespace().collect();
    match words.as_slice() {
        [] | ["list" | "liste"] => {
            let list = all();
            if list.is_empty() {
                println!("{}", t!("bench.none"));
            }
            for b in &list {
                println!("{}  {} · {} {}{}", b.date, po_tui::model_label(&b.model), b.engine, b.engine_version, if b.label.is_empty() { String::new() } else { format!(" · {}", b.label) });
                println!("    {}", line(b));
            }
            println!("\n{}", t!("bench.usage"));
            Ok(())
        }
        ["run" | "mesurer", rest @ ..] => {
            // `port=N`: a server Po did not start (a trial by hand), measured the same way.
            let (port, rest): (Option<u16>, Vec<&str>) = match rest {
                [first, more @ ..] if first.starts_with("port=") => (first["port=".len()..].parse().ok(), more.to_vec()),
                _ => (None, rest.to_vec()),
            };
            let model = match port {
                Some(port) => crate::running::loaded_with(&[format!("http://127.0.0.1:{port}/v1")]).await.into_iter().find(|m| m.port == port),
                None => loaded().await,
            }
            .ok_or_else(|| t!("bench.no_model").to_owned())?;
            let label = rest.join(" ");
            println!("{}", t!("bench.measuring", model = po_tui::model_label(&model.id), port = model.port));
            let info = measure(model.port, &model.id, &model.engine, model.context, &label).await?;
            println!("{}", line(&info));
            Ok(())
        }
        ["import" | "importer", file] => {
            println!("{}", t!("bench.imported", n = import(file)?));
            Ok(())
        }
        ["remove" | "retirer", id @ ..] => {
            let id = id.join(" ");
            println!("{}", if remove(&id)? { t!("bench.removed") } else { t!("bench.not_found") });
            Ok(())
        }
        _ => Err(t!("bench.usage").to_owned()),
    }
}

/// The measures in a few lines, for `/bench` in a session.
pub fn listing() -> Vec<String> {
    let list = all();
    if list.is_empty() {
        return vec![t!("bench.none").to_owned()];
    }
    list.iter().map(|b| format!("{} · {} · {}", po_tui::model_label(&b.model), if b.label.is_empty() { &b.engine } else { &b.label }, line(b))).collect()
}

#[cfg(test)]
mod tests {
    /// Measures are kept, replaced by id, imported, removed; a prompt has about the size asked.
    #[test]
    fn measures_are_kept_and_prompts_sized() {
        let _guard = crate::PREFS_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: tests that touch Po's settings env vars hold PREFS_ENV.
        unsafe { std::env::set_var("PO_BENCH", dir.path().join("bench.json")) };
        let b = |id: &str, date: &str| po_wire::BenchInfo { id: id.into(), model: "m".into(), date: date.into(), write_tps: Some(70.0), ..Default::default() };
        super::add(b("a", "2026-12-01 10:00")).unwrap();
        super::add(b("b", "2026-12-04 10:00")).unwrap();
        super::add(b("a", "2026-12-02 10:00")).unwrap();
        let list = super::all();
        assert_eq!(list.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["b", "a"], "the latest first, one per id");
        let file = dir.path().join("in.json");
        std::fs::write(&file, serde_json::to_string(&vec![b("c", "2026-11-01 10:00")]).unwrap()).unwrap();
        assert_eq!(super::import(file.to_str().unwrap()).unwrap(), 1);
        assert_eq!(super::all().iter().find(|x| x.id == "c").map(|x| x.source.as_str()), Some("import"));
        assert!(super::remove("a").unwrap() && !super::remove("a").unwrap());
        let prompt = super::slice(2_000, 123);
        assert!((2_000 * super::CHARS_PER_TOKEN..2_000 * super::CHARS_PER_TOKEN + 8).contains(&prompt.len()), "{}", prompt.len());
        let (long, codes) = super::with_needles(3_000);
        assert!(codes.iter().all(|c| long.contains(c)));
        unsafe { std::env::remove_var("PO_BENCH") };
    }
}
