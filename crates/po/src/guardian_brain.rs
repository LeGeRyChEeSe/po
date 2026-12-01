//! The guardian's model: while the local engine is paused for a generation, a small model on the
//! spare card (`guardian_model`, `guardian_gpu` in the interface preferences) answers the user
//! with the guardian's tools only. Chosen by measure (2026-12-01): Qwen3.5-9B, right in 5 of 7
//! real scenarios, never dangerous, 4 to 12 s a decision on an RTX 3070 Ti.
//!
//! What a model forgets, the tools hold: `engine_release` refuses while ComfyUI answers or a card
//! other than the guardian's is busy (several models restarted the engine right after stopping
//! ComfyUI, before its memory was free).

use std::time::Duration;

use serde_json::{Value, json};

use crate::guardian;

const PORT: u16 = 8092;
const MAX_CALLS: usize = 6;

const SYSTEM: &str = "You are Po's guardian. The user's main model is paused while a video generation runs in ComfyUI \
on the same GPU; you run on a small second GPU and keep watch until the main model is back. Rules:
- Never restart the main model (engine_release) while ComfyUI still generates or holds memory: both on one GPU freeze the PC.
- Check facts with your read tools before acting; a script's verdict can be wrong.
- Stop ComfyUI only when the user asks, or when the machine is about to run out of memory.
- A request for the main model (code, a task) is passed on with forward_to_po; it is read when the main model is back.
- Answer the user in French, briefly, with what you saw and did.";

/// What the guardian answered and did.
#[derive(Debug, Default)]
pub struct Reply {
    pub answer: String,
    /// To tell the user (a notification).
    pub notices: Vec<String>,
    /// For the main model, read when it is back.
    pub forward: Vec<String>,
}

/// The guardian's model server, started on demand during a pause.
#[derive(Debug, Default)]
pub struct Brain {
    server: Option<std::process::Child>,
}

impl Drop for Brain {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The configured model and card, if the guardian has a model.
fn configured() -> Option<(String, String)> {
    let model = po_i18n::prefs::get_str("guardian_model").filter(|m| std::path::Path::new(m).is_file())?;
    let gpu = po_i18n::prefs::get_str("guardian_gpu").unwrap_or_else(|| "0".into());
    Some((model, gpu))
}

impl Brain {
    pub fn available() -> bool {
        configured().is_some()
    }

    pub fn stop(&mut self) {
        if let Some(mut child) = self.server.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    async fn ensure(&mut self, llama_server: &std::path::Path) -> Result<(), String> {
        if self.server.as_mut().is_some_and(|c| c.try_wait().ok().flatten().is_none()) && healthy().await {
            return Ok(());
        }
        let (model, gpu) = configured().ok_or("no guardian model configured")?;
        let mut command = std::process::Command::new(llama_server);
        command
            .args(["-m", &model, "--host", "127.0.0.1", "--port", &PORT.to_string(), "-ngl", "99", "-c", "8192", "-fa", "on", "--jinja"])
            .args(["--load-mode", "none"])
            .env("CUDA_DEVICE_ORDER", "PCI_BUS_ID")
            .env("CUDA_VISIBLE_DEVICES", &gpu)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        self.server = Some(command.spawn().map_err(|e| format!("{}: {e}", llama_server.display()))?);
        for _ in 0..90 {
            if healthy().await {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        self.stop();
        Err("the guardian's model did not start in 90 s".into())
    }

    /// Answers the user's message with the guardian's tools.
    pub async fn answer(&mut self, llama_server: &std::path::Path, message: &str) -> Result<Reply, String> {
        self.ensure(llama_server).await?;
        let guardian_gpu = configured().map(|(_, gpu)| gpu).unwrap_or_default();
        let client = reqwest::Client::builder().timeout(Duration::from_secs(120)).build().map_err(|e| e.to_string())?;
        let mut messages = vec![json!({"role": "system", "content": SYSTEM}), json!({"role": "user", "content": message})];
        let mut reply = Reply::default();
        for _ in 0..MAX_CALLS {
            let body = json!({"model": "guardian", "temperature": 0.2, "max_tokens": 1024, "messages": messages, "tools": tools()});
            let response: Value = client
                .post(format!("http://127.0.0.1:{PORT}/v1/chat/completions"))
                .json(&body)
                .send()
                .await
                .map_err(|e| e.to_string())?
                .json()
                .await
                .map_err(|e| e.to_string())?;
            let msg = response["choices"][0]["message"].clone();
            let calls = msg["tool_calls"].as_array().cloned().unwrap_or_default();
            if calls.is_empty() {
                reply.answer = msg["content"].as_str().unwrap_or("").trim().to_owned();
                return Ok(reply);
            }
            messages.push(json!({"role": "assistant", "content": msg["content"].as_str().unwrap_or(""), "tool_calls": calls}));
            for call in calls {
                let name = call["function"]["name"].as_str().unwrap_or("");
                let args: Value = serde_json::from_str(call["function"]["arguments"].as_str().unwrap_or("{}")).unwrap_or(Value::Null);
                let result = run_tool(name, &args, &guardian_gpu, &mut reply);
                messages.push(json!({"role": "tool", "tool_call_id": call["id"], "content": result}));
            }
        }
        reply.answer = "(le gardien n'a pas conclu en six étapes)".into();
        Ok(reply)
    }
}

/// `po guardian "<message>"`: starts the guardian's model, asks it once, prints what it answered
/// and did, and stops it.
pub async fn ask_once(message: &str) -> Result<(), String> {
    let local = crate::local_ui::LocalManager::detect();
    let server = local.supervisor.as_ref().map(|s| s.binary().to_path_buf()).ok_or("llama-server not found")?;
    if !Brain::available() {
        return Err("no guardian model: set guardian_model (a .gguf) and guardian_gpu (its card, PCI order)".into());
    }
    let mut brain = Brain::default();
    let started = std::time::Instant::now();
    let reply = brain.answer(&server, message).await;
    brain.stop();
    let reply = reply?;
    println!("{}", reply.answer);
    for notice in &reply.notices {
        println!("  notification: {notice}");
    }
    for note in &reply.forward {
        println!("  pour Po : {note}");
    }
    println!("  ({:.0} s, démarrage du modèle compris)", started.elapsed().as_secs_f64());
    Ok(())
}

async fn healthy() -> bool {
    let Ok(client) = reqwest::Client::builder().timeout(Duration::from_secs(2)).build() else { return false };
    client.get(format!("http://127.0.0.1:{PORT}/health")).send().await.is_ok_and(|r| r.status().is_success())
}

fn tools() -> Value {
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({"type": "function", "function": {"name": name, "description": description,
            "parameters": {"type": "object", "properties": properties, "required": required}}})
    };
    json!([
        tool("comfy_progress", "ComfyUI's queue: whether a generation runs, how many wait.", json!({}), &[]),
        tool("system_resources", "Free RAM, and memory used on each GPU.", json!({}), &[]),
        tool("hold_state", "Whether the engine pause is held, since when and why.", json!({}), &[]),
        tool("job_output", "The last lines a background job wrote.", json!({"id": {"type": "string"}}), &["id"]),
        tool("stop_comfyui", "Interrupts the generation, frees ComfyUI's memory and stops ComfyUI.", json!({"reason": {"type": "string"}}), &["reason"]),
        tool("engine_release", "Ends the pause and starts the main model again. Refused while ComfyUI runs or a card is busy.", json!({}), &[]),
        tool("notify_user", "Sends the user a short notification.", json!({"text": {"type": "string"}}), &["text"]),
        tool("forward_to_po", "Passes a request on to the main model, read when it is back.", json!({"text": {"type": "string"}}), &["text"]),
    ])
}

/// Runs a guardian tool; its result as text for the model.
fn run_tool(name: &str, args: &Value, guardian_gpu: &str, reply: &mut Reply) -> String {
    let text = |key: &str| args[key].as_str().unwrap_or("").trim().to_owned();
    match name {
        "comfy_progress" => comfy_queue(),
        "system_resources" => {
            let facts = guardian::Facts::read();
            let cards: Vec<String> = facts.cards_used_mib.iter().enumerate().map(|(i, mib)| format!("GPU {i}: {mib} MiB used")).collect();
            format!("RAM {:.1} GB free; {}; ComfyUI {}", facts.ram_free_mib as f64 / 1024.0, cards.join(", "), if facts.comfy_answers { "answers" } else { "does not answer" })
        }
        "hold_state" => match po_local::hold::active() {
            Some(hold) => format!("held for {} min, reason: {}", hold.elapsed_secs().div_ceil(60), hold.reason),
            None => "not held".into(),
        },
        "job_output" => po_tools::jobs::output(&text("id"), 20).unwrap_or_else(|| "no such job".into()),
        "stop_comfyui" => match guardian::stop_comfyui() {
            Ok(()) => {
                reply.notices.push(format!("Gardien : ComfyUI arrêté ({}).", text("reason")));
                "ComfyUI stopped, its memory freed".into()
            }
            Err(err) => format!("failed: {err}"),
        },
        "engine_release" => match release_refusal(&guardian::Facts::read(), guardian_gpu) {
            Some(why) => format!("refused: {why}"),
            None => match spawn_release() {
                Ok(()) => {
                    reply.notices.push("Gardien : relance du moteur principal.".into());
                    "the main model is starting again; the pause lifts once it answers".into()
                }
                Err(err) => format!("failed: {err}"),
            },
        },
        "notify_user" => {
            reply.notices.push(format!("Gardien : {}", text("text")));
            "sent".into()
        }
        "forward_to_po" => {
            reply.forward.push(text("text"));
            "kept for the main model".into()
        }
        other => format!("unknown tool {other}"),
    }
}

/// Why the engine must not start now: ComfyUI answers, or a card other than the guardian's holds
/// a model. `None` when it may.
pub fn release_refusal(facts: &guardian::Facts, guardian_gpu: &str) -> Option<String> {
    if facts.comfy_answers {
        return Some("ComfyUI still answers: stop it first".into());
    }
    let own: Option<usize> = guardian_gpu.trim().parse().ok();
    facts
        .cards_used_mib
        .iter()
        .enumerate()
        .find(|(i, mib)| Some(*i) != own && **mib >= 3000)
        .map(|(i, mib)| format!("GPU {i} still holds {mib} MiB: wait until its memory is free"))
}

fn comfy_queue() -> String {
    if !guardian::comfy_answers() {
        return "ComfyUI does not answer (not running)".into();
    }
    match guardian::queue() {
        Some((running, pending)) => format!("ComfyUI answers; running: {running}, pending: {pending}"),
        None => "ComfyUI answers; queue unreadable".into(),
    }
}

fn spawn_release() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut release = std::process::Command::new(exe);
    release.arg("release").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        release.creation_flags(0x0800_0000 | 0x0000_0200);
    }
    release.spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_is_not_restarted_while_comfyui_runs_or_another_card_is_busy() {
        let facts = |comfy, cards: &[u64]| guardian::Facts { ram_free_mib: 50_000, comfy_answers: comfy, cards_used_mib: cards.to_vec() };
        assert!(release_refusal(&facts(true, &[1000, 2]), "0").is_some(), "ComfyUI answers");
        assert!(release_refusal(&facts(false, &[1000, 10_800]), "0").is_some(), "the engine's card still full");
        assert!(release_refusal(&facts(false, &[6000, 2]), "0").is_none(), "only the guardian's own card is busy");
        assert!(release_refusal(&facts(false, &[1000, 2]), "0").is_none());
    }

    #[test]
    fn the_tools_carry_out_and_note_what_they_did() {
        let mut reply = Reply::default();
        assert_eq!(run_tool("notify_user", &json!({"text": "fini"}), "0", &mut reply), "sent");
        run_tool("forward_to_po", &json!({"text": "vérifie la vidéo"}), "0", &mut reply);
        assert_eq!(reply.notices, vec!["Gardien : fini".to_owned()]);
        assert_eq!(reply.forward, vec!["vérifie la vidéo".to_owned()]);
        assert!(run_tool("rm_rf", &json!({}), "0", &mut reply).starts_with("unknown tool"));
    }
}
