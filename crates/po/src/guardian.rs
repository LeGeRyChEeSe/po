//! The guardian: while a script holds the local engine for a generation (`po hold`), Po keeps
//! watch on what the model cannot see then - the machine's memory, ComfyUI, a pause nothing
//! lifts - and acts on the dangerous cases by itself, whatever any model would decide.
//!
//! - RAM about to run out while ComfyUI runs: ComfyUI is stopped at once (the PC froze, the
//!   machine out of memory, 2026-12-01), and the user is told.
//! - A pause that outlives its generation (ComfyUI gone, the cards empty): the user is told once,
//!   with what to do. The engine is not started from here: a second pass (the soundtrack) may
//!   still start ComfyUI again, and both on one card freeze the PC.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

/// Below this much free RAM while ComfyUI runs, ComfyUI is stopped.
pub const RAM_FLOOR_MIB: u64 = 4096;
/// ComfyUI's address.
const COMFY: &str = "127.0.0.1:8188";
/// A card holding more than this is in use (a model loaded).
const CARD_BUSY_MIB: u64 = 3000;
/// How long ComfyUI must have been gone, the cards empty, before a pause counts as forgotten.
const FORGOTTEN_AFTER_SECS: u64 = 300;

/// What the guardian has seen during the current pause.
#[derive(Debug, Default)]
pub struct Guardian {
    /// Seconds into the pause when ComfyUI was last seen running.
    comfy_seen_at: Option<u64>,
    /// When ComfyUI was found gone and the cards empty, in seconds into the pause.
    idle_since: Option<u64>,
    /// The forgotten pause was told (once a pause).
    told_forgotten: bool,
    /// The memory floor was hit and ComfyUI stopped (once a pause).
    stopped_for_ram: bool,
    /// The last pause's length: a shorter one is a new pause.
    last_secs: u64,
}

/// What the machine looks like now.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub ram_free_mib: u64,
    pub comfy_answers: bool,
    /// Memory used on each NVIDIA card, in MiB.
    pub cards_used_mib: Vec<u64>,
}

impl Facts {
    pub fn read() -> Self {
        Self { ram_free_mib: po_local::hardware::memory().1, comfy_answers: comfy_answers(), cards_used_mib: cards_used_mib() }
    }

    fn cards_empty(&self) -> bool {
        !self.cards_used_mib.is_empty() && self.cards_used_mib.iter().all(|used| *used < CARD_BUSY_MIB)
    }
}

/// What the guardian decided this time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// RAM under the floor while ComfyUI runs: stop ComfyUI now.
    StopComfy { ram_free_mib: u64 },
    /// The pause outlived its generation: tell the user.
    Forgotten { minutes: u64 },
}

impl Guardian {
    /// Every few seconds of a pause: what to do, given the facts. Pure: `act` carries it out.
    pub fn decide(&mut self, held_secs: u64, facts: &Facts) -> Vec<Decision> {
        if held_secs < self.last_secs {
            *self = Self::default();
        }
        self.last_secs = held_secs;
        let mut out = Vec::new();
        if facts.comfy_answers {
            self.comfy_seen_at = Some(held_secs);
            self.idle_since = None;
            if facts.ram_free_mib < RAM_FLOOR_MIB && !self.stopped_for_ram {
                self.stopped_for_ram = true;
                out.push(Decision::StopComfy { ram_free_mib: facts.ram_free_mib });
            }
            return out;
        }
        if !facts.cards_empty() {
            self.idle_since = None;
            return out;
        }
        let since = *self.idle_since.get_or_insert(held_secs);
        if held_secs - since >= FORGOTTEN_AFTER_SECS && !self.told_forgotten {
            self.told_forgotten = true;
            out.push(Decision::Forgotten { minutes: held_secs.div_ceil(60) });
        }
        out
    }

    /// One look: reads the machine, decides, acts, and says what to tell the user.
    pub fn tick(&mut self, held_secs: u64) -> Vec<String> {
        let facts = Facts::read();
        self.decide(held_secs, &facts).into_iter().map(act).collect()
    }
}

/// Carries out a decision; returns what to tell the user.
fn act(decision: Decision) -> String {
    match decision {
        Decision::StopComfy { ram_free_mib } => {
            let how = match stop_comfyui() {
                Ok(()) => po_i18n::t!("guardian.stopped").to_owned(),
                Err(err) => po_i18n::t!("guardian.stop_failed", err = err).to_owned(),
            };
            po_i18n::t!("guardian.ram_floor", free = format!("{:.1}", ram_free_mib as f64 / 1024.0), how = how).to_owned()
        }
        Decision::Forgotten { minutes } => po_i18n::t!("guardian.forgotten", minutes = minutes).to_owned(),
    }
}

/// ComfyUI answers on its port.
pub fn comfy_answers() -> bool {
    http("GET", "/system_stats", None).is_some_and(|(status, _)| (200..300).contains(&status))
}

/// ComfyUI's queue: generations running and waiting.
pub fn queue() -> Option<(usize, usize)> {
    let (_, body) = http("GET", "/queue", None)?;
    let value: serde_json::Value = serde_json::from_str(&body).ok()?;
    let count = |key: &str| value[key].as_array().map_or(0, Vec::len);
    Some((count("queue_running"), count("queue_pending")))
}

/// Memory used on each NVIDIA card, in MiB (none when `nvidia-smi` is missing).
pub fn cards_used_mib() -> Vec<u64> {
    let mut command = std::process::Command::new("nvidia-smi");
    command.args(["--query-gpu=memory.used", "--format=csv,noheader,nounits"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let Ok(out) = command.output() else { return Vec::new() };
    String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| l.trim().parse().ok()).collect()
}

/// Interrupts ComfyUI's generation, empties its queue, frees its memory, then ends the process
/// listening on its port (with what it started).
pub fn stop_comfyui() -> Result<(), String> {
    let _ = http("POST", "/interrupt", Some("{}"));
    let _ = http("POST", "/queue", Some(r#"{"clear":true}"#));
    let _ = http("POST", "/free", Some(r#"{"unload_models":true,"free_memory":true}"#));
    let Some(pid) = listening_pid(8188) else {
        return if comfy_answers() { Err("no process found on port 8188".into()) } else { Ok(()) };
    };
    let mut command = std::process::Command::new("taskkill");
    command.args(["/PID", &pid.to_string(), "/T", "/F"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    match command.output() {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => Err(String::from_utf8_lossy(&out.stderr).trim().to_owned()),
        Err(err) => Err(err.to_string()),
    }
}

/// The process listening on a local port, from `netstat -ano`.
fn listening_pid(port: u16) -> Option<u32> {
    let mut command = std::process::Command::new("netstat");
    command.args(["-ano", "-p", "TCP"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let out = command.output().ok()?;
    parse_listening_pid(&String::from_utf8_lossy(&out.stdout), port)
}

fn parse_listening_pid(netstat: &str, port: u16) -> Option<u32> {
    let suffix = format!(":{port}");
    netstat.lines().find_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        match fields.as_slice() {
            [_, local, _, state, pid] if local.ends_with(&suffix) && state.eq_ignore_ascii_case("LISTENING") => pid.parse().ok(),
            _ => None,
        }
    })
}

/// A small HTTP request to ComfyUI, blocking, short timeouts: (status, body).
fn http(method: &str, path: &str, body: Option<&str>) -> Option<(u16, String)> {
    let mut stream = TcpStream::connect_timeout(&COMFY.parse().ok()?, Duration::from_millis(800)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    let body = body.unwrap_or("");
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {COMFY}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).ok()?;
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    let status = response.split_whitespace().nth(1)?.parse().ok()?;
    let text = response.split_once("\r\n\r\n").map(|(_, b)| b.to_owned()).unwrap_or_default();
    Some((status, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(ram_gib: u64, comfy: bool, cards: &[u64]) -> Facts {
        Facts { ram_free_mib: ram_gib * 1024, comfy_answers: comfy, cards_used_mib: cards.to_vec() }
    }

    #[test]
    fn comfy_is_stopped_once_when_memory_runs_out_and_never_for_a_card_still_busy() {
        let mut g = Guardian::default();
        assert!(g.decide(60, &facts(30, true, &[1200, 11000])).is_empty(), "plenty of memory");
        assert_eq!(g.decide(75, &facts(3, true, &[1200, 11000])), vec![Decision::StopComfy { ram_free_mib: 3 * 1024 }]);
        assert!(g.decide(90, &facts(2, true, &[1200, 11000])).is_empty(), "once a pause");
        // ComfyUI gone but a card still full (Strata loading, a second pass): not forgotten.
        assert!(g.decide(900, &facts(30, false, &[1200, 10800])).is_empty());
    }

    #[test]
    fn a_pause_outliving_its_generation_is_told_once_after_five_minutes() {
        let mut g = Guardian::default();
        assert!(g.decide(100, &facts(50, false, &[1100, 2])).is_empty(), "just gone");
        assert!(g.decide(300, &facts(50, false, &[1100, 2])).is_empty());
        assert_eq!(g.decide(400, &facts(50, false, &[1100, 2])), vec![Decision::Forgotten { minutes: 7 }]);
        assert!(g.decide(500, &facts(50, false, &[1100, 2])).is_empty(), "once");
        // A new pause starts over.
        assert!(g.decide(10, &facts(50, false, &[1100, 2])).is_empty());
        assert_eq!(g.decide(320, &facts(50, false, &[1100, 2])).len(), 1);
    }

    #[test]
    fn the_process_listening_on_comfyuis_port_is_found_in_netstat() {
        let text = "  TCP    0.0.0.0:135            0.0.0.0:0              LISTENING       1200\n  TCP    127.0.0.1:8188         0.0.0.0:0              LISTENING       24636\n  TCP    127.0.0.1:8188         127.0.0.1:50000        ESTABLISHED     24636\n";
        assert_eq!(parse_listening_pid(text, 8188), Some(24636));
        assert_eq!(parse_listening_pid(text, 8080), None);
    }
}
