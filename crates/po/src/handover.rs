//! A session taken over here from the Po that holds it.
//!
//! A conversation started on the phone runs in a Po without a terminal. Resumed at the keyboard,
//! it was opened a second time: two processes wrote the same file, each without what the other
//! did. The one that has it now pauses its turn at a safe point, saves and leaves; this one goes
//! on from there, and the phone follows it here (see `service`).

use std::time::{Duration, Instant};

use po_i18n::t;
use serde_json::{Value, json};

use crate::service::{Live, live_sessions};

/// How long a turn is waited for: a model on this PC may write for minutes before a safe point.
const SAFE_POINT: Duration = Duration::from_secs(300);
/// How long the other Po has to save and leave (its server's cache goes to disk first).
const LEAVING: Duration = Duration::from_secs(120);

/// What was left to do where the session was.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Left {
    /// Its turn was running: it goes on here by itself.
    go_on: bool,
    /// The messages that waited for the turn's end.
    queue: Vec<String>,
}

impl Left {
    fn read(info: &Value, go_on: bool) -> Self {
        let queue = info["status"]["queue"].as_array().into_iter().flatten().filter_map(Value::as_str);
        // The messages only: a command waiting there was for that Po.
        let queue = queue.filter(|m| !m.starts_with(['/', '!'])).map(str::to_owned).collect();
        Self { go_on, queue }
    }

    /// Takes it up here, once the session is loaded: its messages sent, or its turn going on.
    pub fn take_up(self) {
        if !self.queue.is_empty() {
            po_tui::send_after_command(self.queue.join("\n\n"));
        } else if self.go_on {
            po_tui::go_on_after_command();
        }
    }
}

fn client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap_or_default()
}

async fn info(http: &reqwest::Client, live: &Live) -> Option<Value> {
    http.get(format!("{}/info", live.url())).timeout(Duration::from_millis(1500)).send().await.ok()?.json().await.ok()
}

async fn post(http: &reqwest::Client, live: &Live, route: &str, body: Value) -> Result<(), String> {
    http.post(format!("{}/{route}", live.url())).json(&body).timeout(Duration::from_secs(30)).send().await.map(|_| ()).map_err(|e| e.to_string())
}

/// The other Po that has the saved session `id` open, with what it says of itself.
pub async fn holder(http: &reqwest::Client, id: &str) -> Option<(Live, Value)> {
    let others = live_sessions().into_iter().filter(|l| l.kind != "labs" && l.pid != std::process::id());
    let asked = futures_util::future::join_all(others.map(|live| async move { info(http, &live).await.map(|i| (live, i)) })).await;
    asked.into_iter().flatten().find(|(_, info)| info["session"].as_str() == Some(id))
}

/// Makes the saved session `id` free to be opened here. `Err`: it is not, and why.
pub async fn take(id: &str) -> Result<Left, String> {
    let http = client();
    let Some((live, first)) = holder(&http, id).await else { return Ok(Left::default()) };
    let title = first["status"]["title"].as_str().filter(|t| !t.is_empty()).unwrap_or(id).to_owned();
    // Someone is at the other keyboard: their window is not closed under them.
    if live.kind != "headless" {
        return Err(t!("cmd.resume.other_terminal", title = title, pid = live.pid));
    }
    let paused = |info: &Value| info["status"]["paused"].as_bool().unwrap_or(false);
    let busy = |info: &Value| info["busy"].as_bool().unwrap_or(false);
    // A turn the user paused there stays paused here.
    let go_on = busy(&first) && !paused(&first);
    let mut now = first;
    let (started, mut asked) = (Instant::now(), None::<Instant>);
    // A turn held by an approval or a question has no safe point to come to: it is stopped where
    // it waits, and the model asks again here.
    while busy(&now) && !now["approval"].as_bool().unwrap_or(false) && !now["question"].as_bool().unwrap_or(false) {
        if started.elapsed() > SAFE_POINT {
            let _ = post(&http, &live, "input", json!(po_wire::Input::Resume)).await;
            po_tui::set_progress(None);
            return Err(t!("cmd.resume.still_working", title = title));
        }
        // Again now and then: a message that waited starts a turn of its own.
        if asked.is_none_or(|at| at.elapsed() > Duration::from_secs(5)) {
            post(&http, &live, "input", json!(po_wire::Input::Pause)).await?;
            asked = Some(Instant::now());
        }
        po_tui::set_progress(Some(t!("cmd.resume.waiting_step", secs = started.elapsed().as_secs())));
        tokio::time::sleep(Duration::from_millis(300)).await;
        match info(&http, &live).await {
            Some(next) => now = next,
            // It ended meanwhile, saved: nothing left to wait for.
            None if !po_tools::jobs::process_alive(live.pid) => break,
            None => {}
        }
    }
    let left = Left::read(&now, go_on);
    let _ = post(&http, &live, "close", json!({"handover": true})).await;
    let leaving = Instant::now();
    while po_tools::jobs::process_alive(live.pid) {
        if leaving.elapsed() > LEAVING {
            po_tui::set_progress(None);
            return Err(t!("cmd.resume.still_closing", title = title));
        }
        po_tui::set_progress(Some(t!("cmd.resume.taking_over").to_owned()));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    po_tui::set_progress(None);
    // What it left running tells its end here.
    po_tools::jobs::take_over(live.pid);
    Ok(left)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_waited_is_read_from_the_session_left() {
        let info = json!({"status": {"queue": ["un", "/state", "deux"], "paused": true}});
        assert_eq!(Left::read(&info, true), Left { go_on: true, queue: vec!["un".into(), "deux".into()] });
        assert_eq!(Left::read(&json!({}), false), Left::default());
    }
}
