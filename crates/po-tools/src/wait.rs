//! Waiting without burning turns: `wait` returns as soon as a condition holds (a file appears, a
//! port opens, a job ends) instead of `sleep` loops in the shell; `remind` has Po woken later
//! with a note of its own, when it rests.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// A `wait` lasts this long at most: past it, the model decides what next.
const MAX_WAIT: Duration = Duration::from_secs(600);
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// What `wait` waits for: true once it holds.
fn holds(kind: &str, value: &str) -> Result<bool, String> {
    match kind {
        "file" => Ok(std::path::Path::new(value).exists()),
        "port" => {
            let port: u16 = value.trim().parse().map_err(|_| format!("not a port: {value}"))?;
            Ok(std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(500)).is_ok())
        }
        "job" => match crate::jobs::get(value) {
            Some(job) => Ok(!crate::jobs::state(&job).running()),
            None => Err(format!("no job {value}: `jobs` lists them")),
        },
        "seconds" => Ok(false),
        other => Err(format!("unknown condition \"{other}\": file, port, job or seconds")),
    }
}

/// The `wait` tool.
pub struct WaitTool;

#[async_trait::async_trait]
impl crate::Tool for WaitTool {
    fn name(&self) -> &str {
        "wait"
    }

    fn spec(&self) -> po_core::ToolSpec {
        po_core::ToolSpec::new(
            "wait",
            "Waits until a condition holds, then returns at once - instead of `sleep` in `bash`: `file` (a path \
             exists), `port` (something listens on 127.0.0.1:<port>), `job` (a background job ended), or `seconds` \
             (just wait). At most 600 s; says whether the condition was met or the time ran out.",
            json!({
                "type": "object",
                "properties": {
                    "until": {"type": "string", "enum": ["file", "port", "job", "seconds"]},
                    "value": {"type": "string", "description": "the path, the port, the job's id, or the number of seconds"},
                    "timeout_seconds": {"type": "integer", "description": "600 at most, 120 by default"}
                },
                "required": ["until", "value"]
            }),
        )
    }

    fn permission(&self, _input: &Value) -> po_core::tool::Permission {
        po_core::tool::Permission::Allow
    }

    async fn run(&self, id: &str, input: Value, _ctx: &crate::ToolContext) -> po_core::ToolOutcome {
        let kind = input.get("until").and_then(Value::as_str).unwrap_or("").to_owned();
        let value = input.get("value").map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned)).unwrap_or_default();
        let timeout = if kind == "seconds" {
            Duration::from_secs(value.trim().parse::<u64>().unwrap_or(0))
        } else {
            Duration::from_secs(input.get("timeout_seconds").and_then(Value::as_u64).unwrap_or(120))
        }
        .min(MAX_WAIT);
        let start = Instant::now();
        loop {
            match holds(&kind, &value) {
                Err(err) => return po_core::ToolOutcome::error(id, err),
                Ok(true) => {
                    return po_core::ToolOutcome::ok(id, format!("{kind} {value}: met after {} s", start.elapsed().as_secs()));
                }
                Ok(false) if start.elapsed() >= timeout => {
                    let text = if kind == "seconds" {
                        format!("waited {} s", timeout.as_secs())
                    } else {
                        format!("{kind} {value}: not met after {} s", timeout.as_secs())
                    };
                    return po_core::ToolOutcome::ok(id, text);
                }
                Ok(false) => tokio::time::sleep(LOOK_EVERY.min(timeout.saturating_sub(start.elapsed()).max(Duration::from_millis(50)))).await,
            }
        }
    }
}

/// Reminders this Po set for itself: when, and the note it reads then.
static REMINDERS: std::sync::Mutex<Vec<(Instant, String)>> = std::sync::Mutex::new(Vec::new());

/// The reminders whose time has come, taken out of the list.
pub fn due_reminders() -> Vec<String> {
    let mut list = REMINDERS.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let (due, later): (Vec<_>, Vec<_>) = list.drain(..).partition(|(at, _)| *at <= now);
    *list = later;
    due.into_iter().map(|(_, note)| note).collect()
}

/// How many reminders wait, and in how many minutes the next one comes.
pub fn pending_reminders() -> (usize, Option<u64>) {
    let list = REMINDERS.lock().unwrap_or_else(|e| e.into_inner());
    let next = list.iter().map(|(at, _)| at.saturating_duration_since(Instant::now()).as_secs().div_ceil(60)).min();
    (list.len(), next)
}

/// The `remind` tool: Po is woken later with a note of its own.
pub struct RemindTool;

#[async_trait::async_trait]
impl crate::Tool for RemindTool {
    fn name(&self) -> &str {
        "remind"
    }

    fn spec(&self) -> po_core::ToolSpec {
        po_core::ToolSpec::new(
            "remind",
            "Has you woken later, once your turn is over and the user has not written meanwhile: in `minutes`, you \
             get `note` back as a message (check a long job, come back to a task). Instead of waiting in the turn.",
            json!({
                "type": "object",
                "properties": {
                    "minutes": {"type": "integer", "description": "1 to 1440"},
                    "note": {"type": "string", "description": "what to do then, for yourself"}
                },
                "required": ["minutes", "note"]
            }),
        )
    }

    fn permission(&self, _input: &Value) -> po_core::tool::Permission {
        po_core::tool::Permission::Allow
    }

    async fn run(&self, id: &str, input: Value, _ctx: &crate::ToolContext) -> po_core::ToolOutcome {
        let minutes = input.get("minutes").and_then(Value::as_u64).unwrap_or(0).clamp(1, 1440);
        let note = input.get("note").and_then(Value::as_str).unwrap_or("").trim().to_owned();
        if note.is_empty() {
            return po_core::ToolOutcome::error(id, "give the `note` you will read then");
        }
        REMINDERS.lock().unwrap_or_else(|e| e.into_inner()).push((Instant::now() + Duration::from_secs(minutes * 60), note.clone()));
        po_core::ToolOutcome::ok(id, format!("you will be woken in {minutes} min with: {note}")).with_display(format!("{minutes} min - {note}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tool;

    #[tokio::test]
    async fn wait_returns_as_soon_as_its_condition_holds_or_its_time_runs_out() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = crate::ToolContext::new(crate::Workspace::new(dir.path()));
        let file = dir.path().join("video.mp4");
        let path = file.to_string_lossy().to_string();
        let later = file.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            std::fs::write(later, "x").unwrap();
        });
        let met = WaitTool.run("w", json!({"until": "file", "value": path, "timeout_seconds": 10}), &ctx).await;
        assert!(met.content.contains("met after"), "{}", met.content);
        let missing = dir.path().join("never").to_string_lossy().to_string();
        let out = WaitTool.run("w", json!({"until": "file", "value": missing, "timeout_seconds": 1}), &ctx).await;
        assert!(out.content.contains("not met"), "{}", out.content);
        let wrong = WaitTool.run("w", json!({"until": "moon", "value": "1"}), &ctx).await;
        assert!(wrong.is_error);
    }

    #[tokio::test]
    async fn a_reminder_comes_back_once_its_time_has_come() {
        let ctx = crate::ToolContext::new(crate::Workspace::new(std::env::temp_dir()));
        RemindTool.run("r", json!({"minutes": 5, "note": "check the video"}), &ctx).await;
        assert!(due_reminders().is_empty(), "not yet");
        assert_eq!(pending_reminders().0, 1);
        REMINDERS.lock().unwrap().iter_mut().for_each(|(at, _)| *at = Instant::now());
        assert_eq!(due_reminders(), vec!["check the video".to_owned()]);
        assert_eq!(pending_reminders().0, 0);
    }
}
