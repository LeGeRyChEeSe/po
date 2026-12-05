//! A problem met while setting Po up (a model that did not start, an engine or a model that did
//! not install), kept so that a local model can be asked what went wrong - only when the user
//! asks (`/diagnose`), with the model they chose: what is sent stays on the PC.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// The last problem met, as Po saw it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Problem {
    /// What Po was doing (`start Qwen4-35B-A3B`, `install llama.cpp b12973`).
    pub doing: String,
    /// What it got back.
    pub error: String,
    pub date: String,
    /// The end of the engine's log, read when the problem happened (later, the newest log may be
    /// another server's - the session's own model).
    pub log: Vec<String>,
}

fn path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("po").join("last-problem.json"))
}

/// Keeps the problem (the last one replaces the former): any process of Po records it, a session
/// diagnoses it later.
pub fn record(doing: impl Into<String>, error: impl Into<String>) {
    let problem = Problem { doing: doing.into(), error: error.into(), date: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(), log: engine_log_tail() };
    if let Some(path) = path()
        && let Ok(text) = serde_json::to_string_pretty(&problem)
    {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, text);
    }
}

pub fn last() -> Option<Problem> {
    serde_json::from_str(&std::fs::read_to_string(path()?).ok()?).ok()
}

/// The last lines of the newest log of an engine Po started (llama.cpp's, the Strata Po installed).
fn engine_log_tail() -> Vec<String> {
    let mut logs: Vec<PathBuf> = std::fs::read_dir(std::env::temp_dir())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("po-llama-")))
        .collect();
    let strata = po_local::install::root().join(po_local::install::STRATA).join("home").join("Local").join("Strata").join("launch");
    logs.extend(std::fs::read_dir(strata).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with(".log")));
    let newest = logs.into_iter().max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    newest.map(|log| po_local::supervisor::log_tail(&log, 25)).unwrap_or_default()
}

/// What the model is given: the problem, the PC, the engines, the end of the newest engine log,
/// and what is expected of it - a cause and the steps to fix it, in the user's language.
pub fn prompt(problem: &Problem) -> String {
    let hardware = po_local::Hardware::detect();
    let cards: Vec<String> = hardware.gpus.iter().map(|g| format!("{} ({} MiB, {} free)", g.name, g.vram_total_mib, g.vram_free_mib)).collect();
    let prefs = po_local::prefs::LocalPrefs::load();
    let llama = po_local::llama::detect(&po_local::llama::Choice::from_prefs(&prefs), &po_local::llama::Env::system(&prefs)).located.map(|l| l.path.display().to_string());
    let strata = po_local::install::active_strata().map(|p| p.display().to_string());
    let log = &problem.log;
    po_i18n::t!(
        "diagnose.prompt",
        doing = problem.doing.clone(),
        error = problem.error.clone(),
        date = problem.date.clone(),
        cards = if cards.is_empty() { "-".to_owned() } else { cards.join(", ") },
        ram = format!("{} MiB ({} free)", hardware.ram_total_mib, hardware.ram_free_mib),
        os = std::env::consts::OS,
        llama = llama.unwrap_or_else(|| "-".into()),
        strata = strata.unwrap_or_else(|| "-".into()),
        log = if log.is_empty() { "-".to_owned() } else { log.join("\n") }
    )
    .to_owned()
}

/// Asks a local model (an OpenAI-like endpoint) for the diagnosis: one answer, no tools, its
/// thinking off where the server allows it.
pub async fn ask(endpoint: &str, model: &str, prompt: &str) -> Result<String, String> {
    let url = format!("{}/chat/completions", endpoint.trim_end_matches('/'));
    let body = serde_json::json!({
        "model": model,
        "messages": [{"role": "user", "content": prompt}],
        "max_tokens": 1200,
        "temperature": 0.2,
        "chat_template_kwargs": {"enable_thinking": false},
    });
    let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(300)).build().map_err(|e| e.to_string())?;
    let response = client.post(&url).json(&body).send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("{}: {}", url, response.status()));
    }
    let value: serde_json::Value = response.json().await.map_err(|e| e.to_string())?;
    let text = value["choices"][0]["message"]["content"].as_str().unwrap_or("").trim();
    // A reasoning block some templates leave in the text: only the answer.
    let text = text.rsplit("</think>").next().unwrap_or(text).trim();
    if text.is_empty() { Err(po_i18n::t!("diagnose.empty").to_owned()) } else { Ok(text.to_owned()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompt_holds_the_problem_and_asks_for_a_cause_and_steps() {
        let problem = Problem { doing: "start Qwen4".into(), error: "failed to create context".into(), date: "2026-12-05 14:00".into(), log: vec!["load_model: failed".into()] };
        let text = prompt(&problem);
        assert!(text.contains("start Qwen4") && text.contains("failed to create context"), "{text}");
    }
}
